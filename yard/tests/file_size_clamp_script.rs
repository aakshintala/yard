//! `scripts/file-size-clamp.sh` (t-896): after a union merge of the ceilings
//! file, an entry above its file's size is lowered to the size.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::Path;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");
const CEILINGS: &str = "yard/scripts/file-size-ceilings.txt";

#[test]
fn an_entry_above_its_files_size_is_clamped_and_one_at_the_size_is_not() {
    let root = hermetic::temp_path("file-size-clamp");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("yard/src")).unwrap();
    std::fs::create_dir_all(root.join("yard/scripts")).unwrap();
    std::fs::write(root.join("yard/src/big.rs"), "x\n".repeat(1908)).unwrap();
    std::fs::write(root.join("yard/src/same.rs"), "x\n".repeat(1600)).unwrap();
    std::fs::write(
        root.join(CEILINGS),
        "# reason\n1958 yard/src/big.rs\n1908 yard/src/big.rs\n1600 yard/src/same.rs\n",
    )
    .unwrap();
    let out = hermetic::command("bash")
        .arg(Path::new(CRATE).join("scripts/file-size-clamp.sh"))
        .arg(&root)
        .output()
        .unwrap();
    let text = std::fs::read_to_string(root.join(CEILINGS)).unwrap();
    let _ = std::fs::remove_dir_all(&root);
    assert!(out.status.success(), "{out:?}");
    assert!(text.contains("1908 yard/src/big.rs"), "{text}");
    assert!(!text.contains("1958"), "{text}");
    assert!(text.contains("1600 yard/src/same.rs"), "{text}");
    assert!(text.contains("# reason"), "{text}");
}
