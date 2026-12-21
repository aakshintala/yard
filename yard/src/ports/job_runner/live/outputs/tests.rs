//! Collection edge cases, including deterministic directory and entry races.

use super::*;
use std::os::unix::fs::symlink;

struct Job(std::path::PathBuf, (u64, u64));
impl Job {
    fn new() -> Self {
        let path = crate::testing::temp_path("helper-outputs");
        fs::create_dir_all(&path).unwrap();
        prepare(&path).unwrap();
        let identity = root_identity(&path).unwrap();
        Self(path, identity)
    }
    fn put(&self, name: &str, bytes: &[u8]) {
        fs::write(self.0.join("out").join(name), bytes).unwrap();
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn limits() -> OutputLimits {
    OutputLimits {
        files: 40,
        mb: 1,
        total_mb: 2,
    }
}
fn skipped(manifest: &Manifest) -> Vec<(&str, &str)> {
    manifest
        .skipped
        .iter()
        .map(|s| (s.name.as_str(), s.reason.as_str()))
        .collect()
}

fn collect(job: &Job, limits: &OutputLimits, listed: impl FnOnce()) -> Manifest {
    let root = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&job.0)
        .unwrap();
    super::collect(&root, limits, Some(job.1), listed)
}

#[test]
fn rename_failure_is_returned_and_temporary_file_is_removed() {
    let job = Job::new();
    let error = finish_with_hook(&job.0, &limits(), Some(job.1), || {
        fs::create_dir(job.0.join(MANIFEST)).unwrap();
    })
    .unwrap_err();
    assert!(matches!(
        error.raw_os_error(),
        Some(libc::EISDIR) | Some(libc::ENOTDIR)
    ));
    assert!(!fs::read_dir(&job.0).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")
    }));
}

#[test]
fn publishing_replaces_planted_directories_and_returns_errors() {
    for populated in [false, true] {
        let job = Job::new();
        job.put("file", b"data");
        fs::create_dir(job.0.join(MANIFEST)).unwrap();
        if populated {
            fs::write(job.0.join(MANIFEST).join("planted"), b"data").unwrap();
        }
        finish(&job.0, &limits(), Some(job.1)).unwrap();
        let manifest: Manifest =
            serde_json::from_slice(&fs::read(job.0.join(MANIFEST)).unwrap()).unwrap();
        assert_eq!(
            manifest.kept,
            vec![Kept {
                name: "file".into(),
                size: 4
            }]
        );
    }
    let job = Job::new();
    fs::remove_dir_all(&job.0).unwrap();
    assert!(finish(&job.0, &limits(), Some(job.1)).is_err());
}

#[test]
fn publishing_a_manifest_replaces_a_symlink_without_touching_its_target() {
    let job = Job::new();
    job.put("file", b"data");
    fs::write(job.0.join("untouched"), b"not a manifest").unwrap();
    symlink("untouched", job.0.join(MANIFEST)).unwrap();
    finish(&job.0, &limits(), Some(job.1)).unwrap();
    let m: Manifest = serde_json::from_slice(&fs::read(job.0.join(MANIFEST)).unwrap()).unwrap();
    assert_eq!(
        m.kept,
        vec![Kept {
            name: "file".into(),
            size: 4
        }]
    );
    assert_eq!(
        fs::read(job.0.join("untouched")).unwrap(),
        b"not a manifest"
    );
    assert!(
        !fs::symlink_metadata(job.0.join(MANIFEST))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(!fs::read_dir(&job.0).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")
    }));
}

#[test]
fn keeps_direct_regular_files_in_bytewise_order_and_preserves_reserved_names() {
    let job = Job::new();
    job.put("z", b"last");
    job.put("text", b"\0\xff");
    job.put("A", b"");
    fs::create_dir(job.0.join("out/directory")).unwrap();
    fs::write(job.0.join("out/directory/nested"), b"no recursion").unwrap();
    symlink("text", job.0.join("out/link")).unwrap();
    let fifo = CString::new(job.0.join("out/pipe").as_os_str().as_encoded_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let m = collect(&job, &limits(), || {});
    assert_eq!(
        m.kept,
        vec![
            Kept {
                name: "A".into(),
                size: 0
            },
            Kept {
                name: "text".into(),
                size: 2
            },
            Kept {
                name: "z".into(),
                size: 4
            }
        ]
    );
    assert_eq!(
        skipped(&m),
        vec![
            ("directory", "not a regular file"),
            ("link", "not a regular file"),
            ("pipe", "not a regular file")
        ]
    );
}

#[test]
fn records_bad_names_and_entries_that_vanish_as_unreadable() {
    let job = Job::new();
    job.put("gone", b"gone");
    // macOS filesystems reject non-UTF-8 names before collection can see them.
    #[cfg(not(target_os = "macos"))]
    fs::write(
        job.0.join("out").join(OsString::from_vec(vec![0xff])),
        b"bad name",
    )
    .unwrap();
    let m = collect(&job, &limits(), || {
        fs::remove_file(job.0.join("out/gone")).unwrap()
    });
    assert!(m.kept.is_empty());
    #[cfg(not(target_os = "macos"))]
    assert_eq!(
        skipped(&m),
        vec![("gone", "unreadable"), ("\u{fffd}", "bad name")]
    );
    #[cfg(target_os = "macos")]
    assert_eq!(skipped(&m), vec![("gone", "unreadable")]);
}

#[test]
fn checks_size_then_count_then_total_and_continues_after_skips() {
    let job = Job::new();
    job.put("a-large", &vec![0; (1 << 20) + 1]);
    job.put("b-full", &vec![0; 1 << 20]);
    job.put("c-total", b"does not fit");
    job.put("d-empty", b"");
    job.put("e-count", b"");
    let l = OutputLimits {
        files: 2,
        mb: 1,
        total_mb: 1,
    };
    let m = collect(&job, &l, || {});
    assert_eq!(
        m.kept,
        vec![
            Kept {
                name: "b-full".into(),
                size: 1 << 20
            },
            Kept {
                name: "d-empty".into(),
                size: 0
            }
        ]
    );
    assert_eq!(
        skipped(&m),
        vec![
            ("a-large", "over file size"),
            ("c-total", "over total size"),
            ("e-count", "over file count")
        ]
    );
    // Even after the count is exhausted, per-file size is checked first.
    let m = collect(&job, &OutputLimits { files: 0, ..l }, || {});
    assert_eq!(m.skipped[0].reason, "over file size");
    assert_eq!(m.skipped[1].reason, "over file count");
}

#[test]
fn a_symlink_swapped_in_after_listing_is_never_followed() {
    let job = Job::new();
    job.put("file", b"kept before swap");
    fs::write(job.0.join("secret"), b"not output").unwrap();
    let m = collect(&job, &limits(), || {
        fs::remove_file(job.0.join("out/file")).unwrap();
        symlink("../secret", job.0.join("out/file")).unwrap();
    });
    assert!(m.kept.is_empty());
    assert_eq!(skipped(&m), vec![("file", "not a regular file")]);
}

#[test]
fn missing_replaced_symlink_and_non_directory_roots_are_empty() {
    for replacement in ["missing", "directory", "symlink", "file"] {
        let job = Job::new();
        job.put("old", b"old");
        fs::rename(job.0.join("out"), job.0.join("original")).unwrap();
        match replacement {
            "directory" => {
                fs::create_dir(job.0.join("out")).unwrap();
                job.put("new", b"new");
            }
            "symlink" => symlink("original", job.0.join("out")).unwrap(),
            "file" => fs::write(job.0.join("out"), b"not a directory").unwrap(),
            _ => {}
        }
        assert_eq!(
            collect(&job, &limits(), || {}),
            Manifest::default(),
            "{replacement}"
        );
    }
}

#[test]
fn replacement_and_planted_identity_are_ignored_and_missing_memory_is_empty() {
    let job = Job::new();
    job.put("original", b"old");
    fs::rename(job.0.join("out"), job.0.join("old")).unwrap();
    fs::create_dir(job.0.join("out")).unwrap();
    job.put("replacement", b"new");
    let replacement = root_identity(&job.0).unwrap();
    fs::write(
        job.0.join("output-root.json"),
        serde_json::to_vec(&replacement).unwrap(),
    )
    .unwrap();
    assert_eq!(collect(&job, &limits(), || {}), Manifest::default());
    finish(&job.0, &limits(), None).unwrap();
    let manifest: Manifest =
        serde_json::from_slice(&fs::read(job.0.join(MANIFEST)).unwrap()).unwrap();
    assert_eq!(manifest, Manifest::default());
}

#[test]
fn replacing_the_output_directory_during_collection_discards_the_manifest() {
    let job = Job::new();
    job.put("file", b"old");
    let m = collect(&job, &limits(), || {
        fs::rename(job.0.join("out"), job.0.join("old")).unwrap();
        fs::create_dir(job.0.join("out")).unwrap();
        job.put("file", b"replacement");
    });
    assert_eq!(m, Manifest::default());
}

#[test]
fn finish_persists_the_amended_manifest_without_trusting_preexisting_json() {
    let job = Job::new();
    job.put("file", b"data");
    finish(&job.0, &limits(), Some(job.1)).unwrap();
    let m: serde_json::Value =
        serde_json::from_slice(&fs::read(job.0.join(MANIFEST)).unwrap()).unwrap();
    assert_eq!(
        m,
        serde_json::json!({"kept": [{"name": "file", "size": 4}], "skipped": []})
    );
    fs::write(
        job.0.join(MANIFEST),
        br#"{"kept":[{"name":"../outside","size":1}],"skipped":[]}"#,
    )
    .unwrap();
    finish(&job.0, &limits(), Some(job.1)).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(job.0.join(MANIFEST)).unwrap())
            .unwrap(),
        m
    );
}
