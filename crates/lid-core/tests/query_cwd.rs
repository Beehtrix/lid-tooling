//! `LidRepo::impact` reads a relative path as root-relative, whatever the
//! process cwd. Its own test binary because it changes the cwd.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use lid_core::LidRepo;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

#[test]
fn root_relative_paths_ignore_the_cwd() {
    let dir = tempfile::tempdir().unwrap();
    let r = dir.path();
    write(
        r,
        "docs/arrows/index.yaml",
        "schema_version: 2\narrows:\n  task:\n    status: MAPPED\n    detail: task/overview.md\n",
    );
    write(r, "docs/arrows/task/overview.md", "# task\n");
    write(
        r,
        "docs/intent/task/task-specs.md",
        "# task\n\n- [x] **TASK-001**: a.\n",
    );
    write(r, "src/a.rs", "// @spec TASK-001\n");
    // Same relative name under the cwd, citing nothing.
    write(r, "sub/src/a.rs", "fn main() {}\n");
    let repo = LidRepo::discover(r).unwrap();

    std::env::set_current_dir(r.join("sub")).unwrap();
    let imp = repo.impact(&[PathBuf::from("src/a.rs")], false);
    std::env::set_current_dir(r).unwrap();

    assert!(imp.unmapped.is_empty(), "{:?}", imp.unmapped);
    assert_eq!(imp.files.len(), 1);
    assert_eq!(imp.files[0].path, PathBuf::from("src/a.rs"));
    let specs: Vec<String> = imp.specs.iter().map(ToString::to_string).collect();
    assert_eq!(specs, ["TASK-001"]);
}
