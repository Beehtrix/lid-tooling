//! Integration tests for `lidc fix`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

use assert_cmd::Command;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// AUTH-001 is open but tested; AUTH-002 is implemented and cited by nothing.
fn project(root: &Path) {
    write(
        root,
        "docs/arrows/index.yaml",
        "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
    );
    write(root, "docs/arrows/auth.md", "# auth\n");
    write(
        root,
        "docs/intent/auth/auth-specs.md",
        "# auth\n\n- [ ] **AUTH-001**: The system shall log in.\n- [x] **AUTH-002**: The system shall log out.\n",
    );
    write(root, "tests/login.rs", "// @spec AUTH-001\n");
}

fn fix(root: &Path, extra: &[&str]) -> serde_json::Value {
    let out = Command::cargo_bin("lidc")
        .unwrap()
        .arg("--root")
        .arg(root)
        .args(["--json", "fix"])
        .args(extra)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn specs(root: &Path) -> String {
    fs::read_to_string(root.join("docs/intent/auth/auth-specs.md")).unwrap()
}

// @spec CLI-020, CLI-021
#[test]
fn fix_lists_the_marker_changes_and_writes_them_only_with_apply() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let before = specs(dir.path());

    let v = fix(dir.path(), &[]);
    assert_eq!(v["applied"], false);
    let titles: Vec<&str> = v["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        ["Mark AUTH-001 implemented", "Mark AUTH-002 open"],
        "{v}"
    );
    assert_eq!(v["fixes"][0]["path"], "docs/intent/auth/auth-specs.md");
    assert_eq!(v["fixes"][0]["line"], 3);
    assert_eq!(specs(dir.path()), before, "a listing must not write");

    let v = fix(dir.path(), &["--apply"]);
    assert_eq!(v["applied"], true);
    let after = specs(dir.path());
    assert!(after.contains("- [x] **AUTH-001**"), "{after}");
    assert!(after.contains("- [ ] **AUTH-002**"), "{after}");
    assert_eq!(fix(dir.path(), &[])["fixes"], serde_json::json!([]));
}

#[test]
fn fix_only_touches_the_checks_it_is_given() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());

    let v = fix(dir.path(), &["--only", "coverage", "--apply"]);

    assert_eq!(v["fixes"].as_array().unwrap().len(), 1, "{v}");
    let after = specs(dir.path());
    assert!(after.contains("- [ ] **AUTH-001**"), "{after}");
    assert!(after.contains("- [ ] **AUTH-002**"), "{after}");
}

fn fix_text(root: &Path, extra: &[&str]) -> String {
    let out = Command::cargo_bin("lidc")
        .unwrap()
        .arg("--root")
        .arg(root)
        .arg("fix")
        .args(extra)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn fix_text_output_lists_rows_and_counts() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());

    let out = fix_text(dir.path(), &[]);
    assert_eq!(
        out,
        "docs/intent/auth/auth-specs.md:3  Mark AUTH-001 implemented  (spec-status-counts)\n\
         docs/intent/auth/auth-specs.md:4  Mark AUTH-002 open  (coverage)\n\
         2 fixes; run `lidc fix --apply` to write them\n"
    );

    let out = fix_text(dir.path(), &["--apply"]);
    assert!(out.ends_with("applied 2 fixes\n"), "{out}");
    assert_eq!(fix_text(dir.path(), &[]), "no fixes\n");
}
