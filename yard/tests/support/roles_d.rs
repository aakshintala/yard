//! Moves the role tables of `yard.example.toml` to `roles.d`, for a test
//! that reads what a command prints: a table in the config file is warned
//! about.

use std::path::Path;

/// Write each `[roles.<name>]` table of `text`, the example config or an
/// edit of it, to `dir/roles.d/<name>.toml`: `text` without them.
pub fn move_tables(dir: &Path, text: &str) -> String {
    std::fs::create_dir_all(dir.join("roles.d")).unwrap();
    let mut text = text.to_string();
    for name in ["surveyor", "flywheel", "switchyard"] {
        let header = format!("\n[roles.{name}]\n");
        let start = text.find(&header).unwrap() + 1;
        let from = start + header.len() - 1;
        let keys: String = text[from..]
            .split_inclusive('\n')
            .take_while(|line| line.contains(" = "))
            .collect();
        std::fs::write(dir.join(format!("roles.d/{name}.toml")), &keys).unwrap();
        text.replace_range(start..from + keys.len(), "");
    }
    text
}
