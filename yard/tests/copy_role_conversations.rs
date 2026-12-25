//! `deploy/copy-role-conversations.py` (t-1998): runs its Python tests, and
//! holds its name for a project folder to the harness layer's.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::Path;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

#[test]
fn copy_role_conversations_tests_pass() {
    let output = hermetic::command("python3")
        .args(["-B", "deploy/test_copy_role_conversations.py"])
        .current_dir(CRATE)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn the_script_names_a_project_folder_as_the_harness_layer_does() {
    let folder = "/etc/yard/roles.d/.activations/my_role-2";
    let program = "import runpy, sys; \
        print(runpy.run_path('deploy/copy-role-conversations.py')['project_name'](sys.argv[1]))";
    let output = hermetic::command("python3")
        .args(["-B", "-c", program, folder])
        .current_dir(CRATE)
        .output()
        .unwrap();
    let var = |name: &str| (name == "HOME").then(|| "/home/x".to_string());
    let dir = harness::claude::sessions_dir(Path::new(folder), &var).unwrap();
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim_end(),
        dir.file_name().unwrap().to_str().unwrap()
    );
}
