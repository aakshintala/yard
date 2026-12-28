//! The app's one way to read and write a saved preference: any serde type, stored through Rune's
//! `Prefs` as the same JSON it held before Rune's prefs dropped serde (D-943-1). Every module that
//! keeps a value in prefs calls `get` and `set` here, so the stored form has one owner.

use rune::prefs::{Prefs, PrefsError};
use rune::rune_json;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// The value saved at `key` as `T`; `None` when nothing is saved there or it no longer reads as `T`.
pub(crate) fn get<T: DeserializeOwned>(prefs: &Prefs, key: &str) -> Option<T> {
    let stored: rune_json::Value = prefs.get(key)?;
    serde_json::from_str(&rune_json::to_string(&stored).ok()?).ok()
}

/// Saves `value` at `key`. As Rune's own `set`, the value is kept in memory even when the save fails.
pub(crate) fn set<T: Serialize + ?Sized>(
    prefs: &mut Prefs,
    key: &str,
    value: &T,
) -> Result<(), PrefsError> {
    let json = serde_json::to_string(value).map_err(|e| PrefsError::Serialize(e.to_string()))?;
    let stored = rune_json::parse_owned(&json).map_err(|e| PrefsError::Serialize(e.to_string()))?;
    prefs.set(key, &stored)
}

#[cfg(test)]
pub(crate) mod tests {
    use rune::prefs::Prefs;
    use serde_json::{Map, Value};

    use crate::ui::{attach::Attached, cards::Submitted, compose::Saved};

    /// A prefs file as the old pin (208e42b8f) wrote it, `serde_json::to_vec_pretty` of the map,
    /// with each type the app keeps: a draft with its picks, a channel's and a thread's unsure
    /// send, a thread's unsure answers, a draft's files, the Mac window's place, the Mac box's pills
    /// and formatting row, the text size and the two column widths.
    pub(crate) const OLD: &str = r#"{
  "box:formatting": false,
  "draft:role:flywheel": {
    "text": "@surveyor see #general and cc @design",
    "picks": [
      {
        "named": {
          "Tag": "surveyor"
        },
        "at": 0
      },
      {
        "named": {
          "Channel": null
        },
        "at": 14
      },
      {
        "named": {
          "Copy": "design"
        },
        "at": 30
      }
    ],
    "markdown": "**bold** ünïcode ✓"
  },
  "draft:role:flywheel:pills": [
    "@surveyor see #general and cc @design",
    [
      [
        0,
        9,
        "surveyor"
      ],
      [
        30,
        37,
        "design"
      ]
    ]
  ],
  "files:draft:role:flywheel": [
    {
      "name": "pasted-1.png",
      "size": 2048,
      "kept": "drafts/pasted-1.png",
      "id": 101,
      "at": 1765900000
    },
    {
      "name": "notes.txt",
      "size": 3,
      "kept": "drafts/notes.txt",
      "id": null,
      "at": 0
    }
  ],
  "origin": "https://yard.example",
  "text-size": 130,
  "unsure-answers:thread:https://yard.example:10": [
    [
      7,
      {
        "draft": "Yes",
        "note": "",
        "files": [],
        "at": -5
      }
    ]
  ],
  "unsure:draft:work:eval": {
    "text": "Sent once",
    "files": [
      101
    ],
    "since": 1765900000
  },
  "unsure:thread:https://yard.example:10": {
    "draft": "Yes and more",
    "words": "Yes",
    "files": [],
    "attached": 1,
    "at": 1765900001,
    "send": 3
  },
  "width:left": 200.0,
  "width:thread": 700.0,
  "window": {
    "position": [
      -1440,
      25
    ],
    "size": [
      1200,
      800
    ],
    "scale": 2.0,
    "maximized": false,
    "full_screen": true
  }
}"#;

    /// Prefs opened on a file holding `OLD`, so a module's own test can read its kept type from it.
    pub(crate) fn old_prefs(tag: &str) -> Prefs {
        let path = file(tag);
        std::fs::write(&path, OLD).unwrap();
        Prefs::at(&path)
    }

    fn file(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("yard-prefs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("prefs.json")
    }

    fn old() -> Map<String, Value> {
        serde_json::from_str(OLD).unwrap()
    }

    #[test]
    fn prefs_saved_before_the_move_read_the_same_after_it() {
        let path = file("old");
        std::fs::write(&path, OLD).unwrap();
        let prefs = Prefs::at(&path);
        for (key, value) in old() {
            assert_eq!(super::get::<Value>(&prefs, &key), Some(value), "{key}");
        }
        // The channel's and the thread's unsure send, the window's place, the box's pills and
        // formatting row, the text size and the widths are read as their own types in those
        // modules' tests (`old_unsure_send_reads`, `old_place_reads`, `old_box_reads`,
        // `old_step_reads`, `old_widths_read`).
        assert_eq!(
            prefs.get::<String>("origin").as_deref(),
            Some("https://yard.example")
        );
        let saved = super::get::<Saved>(&prefs, "draft:role:flywheel").expect("the draft reads");
        let want: Saved = serde_json::from_value(old()["draft:role:flywheel"].clone()).unwrap();
        assert_eq!(saved, want);
        let files = super::get::<Vec<Attached>>(&prefs, "files:draft:role:flywheel").unwrap();
        assert_eq!(
            files
                .iter()
                .map(|f| (f.name.as_str(), f.id))
                .collect::<Vec<_>>(),
            [("pasted-1.png", Some(101)), ("notes.txt", None)]
        );
        let answers = super::get::<Vec<(u64, Submitted)>>(
            &prefs,
            "unsure-answers:thread:https://yard.example:10",
        )
        .unwrap();
        assert_eq!(
            (answers[0].0, answers[0].1.draft.as_str(), answers[0].1.at),
            (7, "Yes", -5)
        );
    }

    /// What is saved now is the same file the old pin wrote, so a move back reads it too.
    #[test]
    fn a_value_saved_after_the_move_is_written_as_before() {
        let path = file("new");
        let mut prefs = Prefs::at(&path);
        for (key, value) in old() {
            super::set(&mut prefs, &key, &value).unwrap();
        }
        let written: Map<String, Value> =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written, old());
    }

    /// Skip test files and files beneath a directory ending in `tests` within the scanned root.
    fn scan_skips(path: &std::path::Path, root: &std::path::Path) -> bool {
        let name = path.file_name().unwrap().to_string_lossy();
        let in_tests_dir = path
            .parent()
            .and_then(|parent| parent.strip_prefix(root).ok())
            .is_some_and(|relative| {
                relative
                    .components()
                    .any(|component| component.as_os_str().to_string_lossy().ends_with("tests"))
            });
        !name.ends_with(".rs") || name == "prefs.rs" || name.ends_with("tests.rs") || in_tests_dir
    }

    #[test]
    fn the_scan_skips_files_under_a_tests_directory_only() {
        use std::path::Path;
        let root = Path::new("src");
        assert!(scan_skips(Path::new("src/x/tests/draft.rs"), root));
        assert!(scan_skips(Path::new("src/x/ui_tests/draft.rs"), root));
        assert!(scan_skips(Path::new("src/x/tests/nested/draft.rs"), root));
        assert!(scan_skips(
            Path::new("src/x/ui_tests/nested/draft.rs"),
            root
        ));
        assert!(!scan_skips(
            Path::new("src/x/testsuite/nested/draft.rs"),
            root
        ));
        assert!(!scan_skips(Path::new("src/x/testsuite.rs"), root));
        assert!(!scan_skips(Path::new("src/x/y.rs"), root));
    }

    #[test]
    fn only_a_ui_tests_directory_beneath_the_scanned_root_is_skipped() {
        let root = std::path::Path::new("/x/ui_tests/app/src");
        assert!(!scan_skips(&root.join("home.rs"), root));
        assert!(scan_skips(&root.join("ui_tests/support.rs"), root));
    }

    /// No module outside this one reads or writes a stored value through Rune's `Prefs` itself: its
    /// `get` and `set` take `crate::prefs` instead, so the stored form has one owner (D-943-1).
    #[test]
    fn no_module_reads_or_writes_a_stored_value_but_through_the_bridge() {
        fn walk(root: &std::path::Path, dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(root, &path, found);
                    continue;
                }
                if scan_skips(&path, root) {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                // What follows the first `#[cfg(test)]` is test code, which may seed a file directly.
                let live = text.split("#[cfg(test)]").next().unwrap();
                for (i, line) in live.lines().enumerate() {
                    let code = line.split("//").next().unwrap();
                    if code.contains("prefs.get") || code.contains("prefs.set(") {
                        found.push(format!("{}:{}: {}", path.display(), i + 1, line.trim()));
                    }
                }
            }
        }
        let mut found = Vec::new();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        walk(&root, &root, &mut found);
        assert!(
            found.is_empty(),
            "these skip the bridge:\n{}",
            found.join("\n")
        );
    }
}
