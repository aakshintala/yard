//! The lint's own tests: what it sees as test code, and what it lets through.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A scratch dir, removed on drop. yard's `testing::TempDir` is out of this
/// crate's reach; a fixed root under `/tmp` keeps the host's `TMPDIR` out,
/// as the lint asks of every test.
struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str, name: &str) -> TempDir {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(format!(
            "/tmp/yard-lint-{}-{prefix}-{name}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The lint finds what it looks for in test code, skips prod code, string
/// literals and comments, and lets a `hermetic:` line through.
#[test]
fn the_lint_sees_test_code_only() {
    let source = concat!(
        "fn prod() { std::process::Command::new(\"git\"); }\n",
        "#[cfg(test)]\n",
        "mod tests {\n",
        "    fn a() { let s = \"Command::new(\"; } // Command::new(\n",
        "    fn b() { let c = '{'; std::env::temp_dir(); }\n",
        "    // hermetic: set by the test above\n",
        "    fn c() { std::env::var(\"X\"); }\n",
        "}\n",
        "fn after() { std::env::temp_dir(); }\n",
    );
    let code = code_only(source);
    let regions = test_regions(&code);
    assert_eq!(regions.len(), 1);
    let (start, end) = regions[0];
    let test = &code[start..end];
    assert_eq!(test.matches("Command::new(").count(), 0);
    assert_eq!(test.matches("temp_dir()").count(), 1);
    assert_eq!(test.matches("env::var(").count(), 1);
    assert!(code[end..].contains("temp_dir()"));
    let lines: Vec<usize> = violations(source, &code, &regions)
        .into_iter()
        .map(|(line, _)| line)
        .collect();
    assert_eq!(lines, [4, 4], "temp_dir, twice over");
}

/// A test under a `cfg` spelled with extra whitespace is test code: a host
/// read in it is seen.
#[test]
fn the_lint_sees_spaced_cfg_attributes() {
    let sources = [
        "#[cfg( test )]\nmod m { fn t() { std::env::var(\"YARD_TOKEN\"); } }\n",
        "#[cfg ( all ( test , unix ) )]\nmod m { fn t() { std::env::var(\"X\"); } }\n",
        "#[\ncfg(test)]\nmod m { fn t() { std::env::var(\"X\"); } }\n",
    ];
    for source in sources {
        assert!(!scan(source, false).is_empty(), "not seen: {source}");
    }
    let prod = "fn prod() { std::env::var(\"X\"); }\n#[cfg(test)]\nmod m { #[test]\nfn t() {} }\n";
    assert!(scan(prod, false).is_empty());
}

/// A `#[test]` outside a `#[cfg(test)]` module is a violation, and a host
/// read in it, or in the helper beside it that it calls, is not missed.
#[test]
fn the_lint_refuses_a_test_outside_a_test_module() {
    let sources = [
        "fn prod() {}\n#[test]\nfn t() { std::env::var(\"YARD_TOKEN\"); }\n",
        "#[ test ]\nfn t() { helper(); }\nfn helper() { std::env::var(\"YARD_TOKEN\"); }\n",
        "#[tokio::test]\nasync fn t() { helper(); }\nfn helper() { std::env::var_os(\"X\"); }\n",
        "#[test]\nfn t() {}\n",
        "#[cfg(test)]\n#[test]\nfn standalone() {}\n",
        "#[cfg(test)]\nfn helper() {}\n#[test]\nfn standalone() {}\n",
    ];
    for source in sources {
        let found = scan(source, false);
        assert!(
            found
                .iter()
                .any(|(_, what)| what.contains("outside a #[cfg(test)]")),
            "not seen: {source}"
        );
    }
    // Whole in a test file, the same helper is checked as test code.
    let helper = "#[test]\nfn t() { helper(); }\nfn helper() { std::env::var(\"X\"); }\n";
    assert!(!scan(helper, true).is_empty());
}

/// A test-only import is test code: a host read through it is seen, by
/// the whole check and not by its spelling rules alone.
#[test]
fn the_lint_sees_a_host_read_through_a_test_only_import() {
    let sources = [
        "#[cfg(test)] use std::env::var;\n#[cfg(test)]\nmod m { #[test] fn leaks() { super::var(\"YARD_TOKEN\"); } }\n",
        "#[cfg(test)]\nuse std::env::var;\n#[test]\nfn leaks() { var(\"YARD_TOKEN\"); }\n",
        "#[cfg(test)]\nuse std::env::{self, vars};\nfn prod() {}\n",
        "#[cfg(test)]\nuse std::env::*;\nfn prod() {}\n",
    ];
    for source in sources {
        let found = scan(source, false);
        assert!(
            found
                .iter()
                .any(|(_, what)| what.contains("reads only variables")),
            "not seen: {source}: {found:?}"
        );
    }
    // An import that is not under a test attribute is production code's.
    let prod = "use std::env::var;\nfn prod() { var(\"X\"); }\n#[cfg(test)]\nmod m {}\n";
    assert!(scan(prod, false).is_empty());
}

/// A name production code imports from `std::env` is a host read when a
/// test calls it, or imports it, through `super`.
#[test]
fn the_lint_sees_a_host_read_through_a_production_import() {
    let sources = [
        "use std::env::var;\n#[cfg(test)]\nmod m { #[test] fn t() { super::var(\"YARD_TOKEN\"); } }\n",
        "use std::env::var as read;\n#[cfg(test)]\nmod m { use super::*; #[test] fn t() { read(\"X\"); } }\n",
        "use std::env::{self, vars_os};\n#[cfg(test)]\nmod m { use super::vars_os; }\n",
        "use std::env::*;\n#[cfg(test)]\nmod m { #[test] fn t() { super::temp_dir(); } }\n",
    ];
    for source in sources {
        let found = scan(source, false);
        assert!(!found.is_empty(), "not seen: {source}");
    }
    // The production use, a method of that name and a test's own `fn var`
    // are not host reads.
    let fine = [
        "use std::env::var;\nfn prod() { var(\"X\"); }\n#[cfg(test)]\nmod m {}\n",
        "use std::env::var;\n#[cfg(test)]\nmod m { fn var() {} #[test] fn t() { x.var(); } }\n",
        "use std::env::var;\n#[cfg(test)]\nmod m { #[test] fn t() {\n// hermetic: the test set it\nsuper::var(\"X\"); } }\n",
    ];
    for source in fine {
        let found = scan(source, false);
        assert!(found.is_empty(), "wrongly seen: {source}: {found:?}");
    }
}

/// Test code is every module a test module declares, however the file is
/// found (a `#[path]`, a nested dir, another attribute in between), and
/// every file under `tests/`, a `fixtures` dir included.
#[test]
fn test_modules_are_followed_to_their_files() {
    let root = TempDir::new("test-files", "follow");
    let write = |name: &str, text: &str| {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    };
    let lib = write(
        "src/lib.rs",
        "mod prod;\n#[cfg(test)]\nmod unit;\n#[cfg(test)]\n#[path = \"support.rs\"]\nmod support;\n\
         #[path = \"hooks.rs\"] #[cfg(all(test, unix))] mod hooks;\n",
    );
    let prod = write("src/prod.rs", "fn p() { std::env::var(\"X\"); }\n");
    let unit = write(
        "src/unit.rs",
        "mod child;\n#[path = \"loose.rs\"] mod loose;\n",
    );
    let child = write("src/unit/child.rs", "mod grandchild;\n");
    let grandchild = write("src/unit/child/grandchild.rs", "fn g() {}\n");
    let loose = write("src/loose.rs", "fn l() {}\n");
    let support = write("src/support.rs", "fn s() { std::env::var(\"X\"); }\n");
    let hooks = write("src/hooks.rs", "fn h() {}\n");
    let helper = write(
        "tests/fixtures/helper.rs",
        "fn h() { std::env::var(\"X\"); }\n",
    );
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    rust_files(&root.join("tests"), &mut files);
    assert!(files.contains(&helper));
    let whole = test_files(&files);
    for file in [
        &unit,
        &child,
        &grandchild,
        &loose,
        &support,
        &hooks,
        &helper,
    ] {
        assert!(whole.contains(file), "{} is test code", file.display());
    }
    for file in [&lib, &prod] {
        assert!(!whole.contains(file), "{} is not", file.display());
    }
    // A helper-only module is scanned whole, so its host read is seen.
    assert!(!scan(&std::fs::read_to_string(&support).unwrap(), true).is_empty());
}

/// An out-of-line module declared inside an inline `#[cfg(test)]` module
/// is test code, found under the inline module's name.
#[test]
fn a_module_inside_an_inline_test_module_is_scanned_whole() {
    let root = TempDir::new("test-files", "inline");
    let write = |name: &str, text: &str| {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    };
    write(
        "src/lib.rs",
        "mod prod { mod other; }\n#[cfg(test)]\nmod unit { mod support; }\n",
    );
    let support = write("src/unit/support.rs", "fn s() { std::env::var(\"X\"); }\n");
    let other = write("src/prod/other.rs", "fn o() {}\n");
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    let whole = test_files(&files);
    assert!(
        whole.contains(&support),
        "{} is test code",
        support.display()
    );
    assert!(!whole.contains(&other));
}

/// The repo's own `src/test_wait.rs`, which the test-only `src/testing.rs`
/// loads by `#[path]`, is test code whole, so its host read needs the
/// `hermetic:` line it has.
#[test]
fn the_wait_module_testing_loads_is_scanned_whole() {
    // yard's own crate, the workspace root above this one.
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(test_files(&files).contains(&src.join("test_wait.rs")));
    let text = std::fs::read_to_string(src.join("test_wait.rs")).unwrap();
    assert!(scan(&text, true).is_empty());
    let bare = text.replace("hermetic:", "excuse:");
    assert!(!scan(&bare, true).is_empty());
}

/// Reading the host is caught however it is spelled: an import of the
/// function, spaces in the path, a renamed module, a glob.
#[test]
fn the_lint_sees_every_spelling_of_a_host_read() {
    let spellings = [
        "use std::env::var;\nfn t() { var(\"YARD_TOKEN\"); }",
        "fn t() { std::env :: var (\"YARD_TOKEN\"); }",
        "fn t() { std::env\n    ::var_os(\"X\"); }",
        "use std::env::{self, vars_os};\nfn t() { vars_os(); }",
        "use std::{env::{self as e, var as v}};\nfn t() { v(\"X\"); }",
        "use std::env::*;\nfn t() { var(\"X\"); }",
        "use std::env as e;\nfn t() { e::var(\"X\"); }",
        "use std::env::temp_dir;\nfn t() { temp_dir(); }",
        "fn t() { let read = std::env::var; read(\"X\"); }",
        "use std::process::Command as C;\nfn t() { C::new(\"git\"); }",
        "fn t() { std::process::Command\n    ::new (\"git\"); }",
    ];
    for source in spellings {
        let code = code_only(source);
        let found = violations(source, &code, &[(0, code.len())]);
        assert!(!found.is_empty(), "not seen: {source}");
    }
    let fine = [
        "use std::env;\nfn t() { env::set_var(\"X\", \"1\"); env::args(); }",
        "fn t() { let my_env = 1; hermetic::opt_in(\"X\"); }",
        "fn t() { // hermetic: set by the test\n std::env::var(\"X\"); }",
    ];
    for source in fine {
        let code = code_only(source);
        let found = violations(source, &code, &[(0, code.len())]);
        assert!(found.is_empty(), "wrongly seen: {source}: {found:?}");
    }
}
