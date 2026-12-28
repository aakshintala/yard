//! Evidence about retaining Cargo artifacts across changes; the guard stays in place.
use super::*;

#[test]
fn old_changed_source_can_keep_a_stale_binary() {
    let root = scratch("reuse-old-source");
    let (dir, target) = (root.join("tree"), root.join("target"));
    tree(&dir, "before", None);
    assert_eq!(run(&dir, &target), "before");
    fs::write(
        dir.join("src/main.rs"),
        "fn main() { println!(\"after\"); }\n",
    )
    .unwrap();
    age(&dir.join("src/main.rs"));
    assert_eq!(
        run(&dir, &target),
        "before",
        "the stale-reuse reproduction changed"
    );
    assert_eq!(build(&dir, &target).1, "after");
}

#[test]
fn removed_module_must_not_build_successfully() {
    let root = scratch("reuse-removed");
    let (dir, target) = (root.join("tree"), root.join("target"));
    tree(&dir, "unused", None);
    fs::write(
        dir.join("src/main.rs"),
        "mod message; fn main() { message::say(); }\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/message.rs"),
        "pub fn say() { println!(\"before\"); }\n",
    )
    .unwrap();
    assert_eq!(run(&dir, &target), "before");
    fs::remove_file(dir.join("src/message.rs")).unwrap();
    let output = crate::testing::toolchain_command("cargo")
        .args(["build", "--offline"])
        .current_dir(&dir)
        .envs(env())
        .env("CARGO_TARGET_DIR", &target)
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "a removed module must not yield a successful build"
    );
}

#[test]
fn interrupted_build_requires_a_clean_retry() {
    let root = scratch("reuse-interrupted");
    let (dir, target) = (root.join("tree"), root.join("target"));
    tree(&dir, "before", None);
    build(&dir, &target);
    fs::write(
        dir.join("src/main.rs"),
        "fn main() { println!(\"after\"); }\n",
    )
    .unwrap();
    prepare(&dir, &dir, &target, &env()).unwrap();
    assert!(!target.join(RECORD).exists());
    let (prepared, said) = build(&dir, &target);
    assert!(matches!(prepared, Prepared::Cleaned(_)));
    assert_eq!(said, "after");
}

#[test]
fn another_manifest_path_requires_a_clean() {
    let root = scratch("reuse-path");
    let (a, b, target) = (root.join("a"), root.join("b"), root.join("target"));
    for dir in [&a, &b] {
        tree(dir, "unused", None);
        fs::write(
            dir.join("src/main.rs"),
            "fn main() { println!(\"{}\", env!(\"CARGO_MANIFEST_DIR\")); }\n",
        )
        .unwrap();
        age(&dir.join("src/main.rs"));
    }
    assert_eq!(
        build(&a, &target).1,
        a.canonicalize().unwrap().display().to_string()
    );
    assert_eq!(
        run(&b, &target),
        a.canonicalize().unwrap().display().to_string(),
        "kept artifacts should reproduce the stale manifest path"
    );
    let (prepared, said) = build(&b, &target);
    assert!(matches!(prepared, Prepared::Cleaned(_)));
    assert_eq!(said, b.canonicalize().unwrap().display().to_string());
}

#[test]
fn an_untagged_nested_target_requires_cleaning() {
    let root = scratch("reuse-nested");
    let (a, b, target) = (root.join("a"), root.join("b"), root.join("target"));
    let nested = target.join("nested");
    tree(&a, "before", None);
    tree(&b, "after", None);
    age(&b.join("src/main.rs"));
    build(&a, &target);
    assert_eq!(run(&a, &nested), "before");
    fs::remove_file(nested.join("CACHEDIR.TAG")).unwrap();
    assert_eq!(
        run(&b, &nested),
        "before",
        "kept nested artifacts should reproduce the stale binary"
    );
    build(&b, &target);
    assert_eq!(run(&b, &nested), "after");
}

#[test]
fn declared_build_script_environment_is_refreshed() {
    let root = scratch("reuse-env");
    let (dir, target) = (root.join("tree"), root.join("target"));
    tree(&dir, "unused", None);
    fs::write(dir.join("build.rs"), "fn main() { println!(\"cargo:rerun-if-env-changed=YARD_REUSE_TEST\"); println!(\"cargo:rustc-env=VALUE={}\", std::env::var(\"YARD_REUSE_TEST\").unwrap()); }\n").unwrap();
    fs::write(
        dir.join("src/main.rs"),
        "fn main() { println!(\"{}\", env!(\"VALUE\")); }\n",
    )
    .unwrap();
    let run_env = |value: &str| {
        let output = crate::testing::toolchain_command("cargo")
            .args(["run", "-q", "--offline"])
            .current_dir(&dir)
            .envs(env())
            .env("CARGO_TARGET_DIR", &target)
            .env("YARD_REUSE_TEST", value)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    assert_eq!(run_env("before"), "before");
    assert_eq!(run_env("after"), "after");
}
