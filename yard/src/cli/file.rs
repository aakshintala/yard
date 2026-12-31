//! `yard file` and `yard post --file` (`docs/design/console-api.md`,
//! Amendment 2026-12-06 (12), and D-318-1 part 1).
//!
//! A role's file travels in chunks on the socket it already uses: `file
//! begin` with the name and size, `file chunk` with at most 512 KiB of
//! bytes each, in order, then `file end` with the hash, which `yardd`
//! checks as it checks the console's upload. `yard file get` reads one back
//! with `file read`, by offset and length. The client sends these; `yardd`
//! never opens a path a caller names.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use base64::Engine as _;
use serde_json::{Value, json};

use super::{CliError, Command, FileCommand, Output, escape, named};
use crate::config::Config;
use crate::store::{CHUNK_MAX_BYTES, FileRow, Post, Purge, Store, StoreError};

fn base64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

/// What `yard file purge` prints: each unused hash with its size, then a
/// summary line.
fn purge_text(purge: &Purge) -> String {
    let mut lines: Vec<String> = purge
        .hashes
        .iter()
        .map(|unused| format!("{} {} bytes", unused.hash, unused.bytes))
        .collect();
    lines.push(match (purge.deleted, purge.hashes.len()) {
        (_, 0) => "no stored bytes are unused".to_string(),
        (true, n) => format!("deleted {n} unused, {} bytes", purge.bytes),
        (false, n) => format!(
            "{n} unused, {} bytes: run again with --yes to delete them",
            purge.bytes
        ),
    });
    lines.join("\n")
}

/// Run a `yard file` command against the store.
pub(super) fn file_command(
    command: &FileCommand,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    match command {
        // Over the socket the client reads with `file read`, and a path is
        // refused; this is `--direct`.
        FileCommand::Get { id, out, by } => {
            let row = store.readable_file(*id, named(by)?)?;
            let bytes = store.file_bytes(&row)?;
            if (bytes.len() as u64) < row.size {
                return Err(CliError::Service(format!(
                    "file {id} holds {} bytes of the {} recorded; nothing was written to {}",
                    bytes.len(),
                    row.size,
                    out.display()
                )));
            }
            std::fs::write(out, &bytes).map_err(CliError::Body)?;
            got(&row, out)
        }
        FileCommand::Rm { id, by } => {
            let row = store.remove_file(*id, named(by)?)?;
            let text = format!("{} was removed", row.name);
            Output::new(listed(&row), text)
        }
        FileCommand::Purge { yes } => {
            let purge = store.purge_files(*yes)?;
            let text = purge_text(&purge);
            Output::new(purge, text)
        }
        FileCommand::Begin { name, size, by } => {
            let id = store.begin_upload(
                name,
                *size,
                named(by)?,
                &crate::settings::file_limits(config, store),
            )?;
            Output::new(json!({ "upload": id }), id.to_string())
        }
        FileCommand::Chunk { upload, offset, by } => {
            let mut text = String::new();
            stdin.read_to_string(&mut text).map_err(CliError::Body)?;
            let bytes = base64()
                .decode(text.trim())
                .map_err(|error| CliError::Usage(format!("a chunk is base64: {error}")))?;
            let held = store.upload_chunk(
                *upload,
                named(by)?,
                *offset,
                &bytes,
                &crate::settings::file_limits(config, store),
            )?;
            Output::new(json!({ "upload": upload, "held": held }), held.to_string())
        }
        FileCommand::End { upload, hash, by } => {
            let row = store.end_upload(
                *upload,
                named(by)?,
                hash,
                &crate::settings::file_limits(config, store),
            )?;
            Output::new(listed(&row), row.id.to_string())
        }
        FileCommand::Read {
            id,
            offset,
            length,
            by,
        } => {
            let part = store.read_file_part(*id, named(by)?, *offset, *length)?;
            let value = json!({ "size": part.file.size, "bytes": base64().encode(&part.bytes) });
            Output::new(value, String::new())
        }
    }
}

/// A file as `yard read` lists it.
fn listed(row: &FileRow) -> Value {
    json!({ "id": row.id, "name": row.name, "kind": row.kind, "size": row.size })
}

fn got(row: &FileRow, out: &Path) -> Result<Output, CliError> {
    let text = format!("{}\t{} bytes\t{}", row.name, row.size, out.display());
    Output::new(listed(row), text)
}

/// Upload the file at `path` through `ask`, as `by`: the id of the upload,
/// waiting for its post. A refusal names the file.
pub(super) fn upload(
    path: &Path,
    by: Option<&str>,
    ask: &mut dyn FnMut(Command, String) -> Result<Output, CliError>,
) -> Result<i64, CliError> {
    let refused = |error: CliError| CliError::Usage(format!("{}: {error}", path.display()));
    let bytes = std::fs::read(path).map_err(|error| refused(CliError::Body(error)))?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let by = by.map(str::to_string);
    let file = |command| Command::File { command };
    let begun = ask(
        file(FileCommand::Begin {
            name,
            size: bytes.len() as u64,
            by: by.clone(),
        }),
        String::new(),
    )
    .map_err(refused)?;
    let upload = begun.value["upload"]
        .as_i64()
        .ok_or_else(|| refused(CliError::Service("yardd gave no upload id".into())))?;
    let mut offset = 0u64;
    for chunk in bytes.chunks(CHUNK_MAX_BYTES) {
        let command = file(FileCommand::Chunk {
            upload,
            offset,
            by: by.clone(),
        });
        ask(command, base64().encode(chunk)).map_err(refused)?;
        offset += chunk.len() as u64;
    }
    let hash = crate::service::owner::sha256_hex(&bytes);
    let ended = ask(file(FileCommand::End { upload, hash, by }), String::new()).map_err(refused)?;
    ended.value["id"]
        .as_i64()
        .ok_or_else(|| refused(CliError::Service("yardd gave no file id".into())))
}

/// `yard file get` through `ask`: read the file in parts and write `out`.
pub(super) fn get(
    id: i64,
    out: &Path,
    by: Option<String>,
    ask: &mut dyn FnMut(Command, String) -> Result<Output, CliError>,
) -> Result<Output, CliError> {
    let mut bytes = Vec::new();
    let size = loop {
        let command = Command::File {
            command: FileCommand::Read {
                id,
                offset: bytes.len() as u64,
                length: CHUNK_MAX_BYTES as u64,
                by: by.clone(),
            },
        };
        let part = ask(command, String::new())?;
        let size = part.value["size"].as_u64().unwrap_or(0);
        let chunk = base64()
            .decode(part.value["bytes"].as_str().unwrap_or(""))
            .map_err(|error| {
                CliError::Service(format!("yardd sent a part that is not base64: {error}"))
            })?;
        bytes.extend_from_slice(&chunk);
        if bytes.len() as u64 >= size {
            break size;
        }
        // Short of the recorded size and nothing more to read: the stored
        // bytes were cut after the row was made.
        if chunk.is_empty() {
            return Err(CliError::Service(format!(
                "file {id} holds {} bytes of the {size} recorded; nothing was written to {}",
                bytes.len(),
                out.display()
            )));
        }
    };
    std::fs::write(out, &bytes).map_err(CliError::Body)?;
    let text = format!("{} bytes\t{}", bytes.len(), out.display());
    Output::new(json!({ "id": id, "size": size }), text)
}

/// One file under its post in `yard read`'s lines: `file`, id, kind, size
/// and the name escaped, tab-separated.
/// A removed file ends its line with `removed`, one whose bytes are gone
/// with `missing`.
fn file_line(row: &FileRow) -> String {
    let mut line = format!(
        "file\t{}\t{}\t{}\t{}",
        row.id,
        row.kind.word(),
        row.size,
        escape(&row.name)
    );
    if row.removed {
        line.push_str("\tremoved");
    } else if row.missing {
        line.push_str("\tmissing");
    }
    line
}

/// `output` of a read of `posts`, with each post's files, removed ones
/// included and marked, as the console's reads give them (`[]` for a post
/// with none): `files` on the post in JSON, and a line each after the
/// post's line, or for a body printed as it is, in the notes. A post's page
/// is given as its plain form: `page_text` in JSON, and after the body in
/// text.
pub(super) fn with_files(
    store: &Store,
    mut output: Output,
    posts: &[i64],
) -> Result<Output, CliError> {
    let mut files = store.post_files(posts)?;
    for post in posts {
        files.entry(*post).or_default();
    }
    let skills = store.post_skills(posts)?;
    add_files(&mut output.value, &files);
    add_skills(&mut output.value, &skills);
    let pages = store.page_texts(posts)?;
    if !pages.is_empty() {
        add_pages(&mut output, &pages);
    }
    if files.values().all(Vec::is_empty) && skills.values().all(Vec::is_empty) {
        return Ok(output);
    }
    let skills_line =
        |names: &Vec<String>| (!names.is_empty()).then(|| format!("skills: {}", names.join(", ")));
    if output.raw {
        output.notes.extend(skills.values().filter_map(skills_line));
        output.notes.extend(files.values().flatten().map(file_line));
        return Ok(output);
    }
    output.text = output
        .text
        .lines()
        .flat_map(|line| {
            let id = line
                .split('\t')
                .next()
                .and_then(|id| id.parse::<i64>().ok());
            let on = id.and_then(|id| files.get(&id));
            let brought = id.and_then(|id| skills.get(&id)).and_then(skills_line);
            std::iter::once(line.to_string())
                .chain(brought)
                .chain(on.into_iter().flatten().map(file_line))
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok(output)
}

/// Put each page's plain form in `output`, whose post lines hold their
/// bodies escaped.
fn add_pages(output: &mut Output, pages: &BTreeMap<i64, String>) {
    page_fields(&mut output.value, pages);
    let shown = |text: &str| format!("\n\nPage:\n{text}");
    if output.raw {
        output.text.extend(pages.values().map(|text| shown(text)));
        return;
    }
    let lines: Vec<String> = output
        .text
        .lines()
        .map(|line| {
            let id = line.split('\t').next().and_then(|id| id.parse().ok());
            match id.and_then(|id: i64| pages.get(&id)) {
                Some(text) => format!("{line}{}", escape(&shown(text))),
                None => line.to_string(),
            }
        })
        .collect();
    output.text = lines.join("\n");
}

/// Put `page_text` on each post object in `value` that has a page.
fn page_fields(value: &mut Value, pages: &BTreeMap<i64, String>) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| page_fields(item, pages)),
        Value::Object(map) => {
            let id = map.get("id").and_then(Value::as_i64);
            if map.contains_key("sender")
                && let Some(text) = id.and_then(|id| pages.get(&id))
            {
                map.insert("page_text".into(), json!(text));
            }
            map.values_mut().for_each(|item| page_fields(item, pages));
        }
        _ => {}
    }
}

/// `posts` as JSON the way `yard read` gives them, each with its `files`.
pub(crate) fn posts_json(store: &Store, posts: &[Post]) -> Result<Value, StoreError> {
    let ids: Vec<i64> = posts.iter().map(|post| post.id).collect();
    let mut files = store.post_files(&ids)?;
    for id in &ids {
        files.entry(*id).or_default();
    }
    let skills = store.post_skills(&ids)?;
    let mut value = serde_json::to_value(posts)?;
    add_files(&mut value, &files);
    add_skills(&mut value, &skills);
    Ok(value)
}

/// Put the skills each post brought on its object in `value`, as
/// [`add_files`] does its files.
fn add_skills(value: &mut Value, skills: &BTreeMap<i64, Vec<String>>) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| add_skills(item, skills)),
        Value::Object(map) => {
            let id = map.get("id").and_then(Value::as_i64);
            if map.contains_key("sender")
                && let Some(names) = id.and_then(|id| skills.get(&id))
            {
                map.insert("skills".into(), serde_json::json!(names));
            }
            for (key, inner) in map.iter_mut() {
                if key != "files" && key != "skills" {
                    add_skills(inner, skills);
                }
            }
        }
        _ => {}
    }
}

/// Put `files` on each post object in `value`: one with an `id` and a
/// `sender`.
fn add_files(value: &mut Value, files: &BTreeMap<i64, Vec<FileRow>>) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| add_files(item, files)),
        Value::Object(map) => {
            let id = map.get("id").and_then(Value::as_i64);
            if map.contains_key("sender")
                && let Some(on) = id.and_then(|id| files.get(&id))
            {
                map.insert(
                    "files".into(),
                    on.iter()
                        .map(|row| serde_json::to_value(row).unwrap_or(Value::Null))
                        .collect(),
                );
            }
            for (key, inner) in map.iter_mut() {
                if key != "files" {
                    add_files(inner, files);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::PurgeHash;

    #[test]
    fn purge_lists_each_hash_with_its_own_size() {
        let purge = Purge {
            hashes: vec![
                PurgeHash {
                    hash: "aa".into(),
                    bytes: 3,
                },
                PurgeHash {
                    hash: "bb".into(),
                    bytes: 40,
                },
            ],
            bytes: 43,
            deleted: false,
        };
        assert_eq!(
            purge_text(&purge),
            "aa 3 bytes\nbb 40 bytes\n2 unused, 43 bytes: run again with --yes to delete them"
        );
        let json = serde_json::to_value(&purge).unwrap();
        assert_eq!(json["hashes"][1], json!({ "hash": "bb", "bytes": 40 }));
    }
}
