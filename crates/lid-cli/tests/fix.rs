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

/// Make `dir` read-only, so no file can be created in it. `false` when the
/// process can write there anyway (running as root), and the test cannot
/// make a write fail.
#[cfg(unix)]
fn lock(dir: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o555)).unwrap();
    let probe = dir.join(".probe");
    if fs::write(&probe, "").is_ok() {
        fs::remove_file(probe).unwrap();
        return false;
    }
    true
}

#[cfg(unix)]
fn unlock(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
}

// @spec CLI-031
#[cfg(unix)]
#[test]
fn a_failed_apply_names_the_fixes_already_written() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    write(
        dir.path(),
        "docs/arrows/index.yaml",
        "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n  billing:\n    status: MAPPED\n    detail: billing.md\n",
    );
    write(dir.path(), "docs/arrows/billing.md", "# billing\n");
    write(
        dir.path(),
        "docs/intent/billing/billing-specs.md",
        "# billing\n\n- [ ] **BILLING-001**: The system shall bill.\n",
    );
    write(dir.path(), "tests/bill.rs", "// @spec BILLING-001\n");
    let billing = dir.path().join("docs/intent/billing");
    if !lock(&billing) {
        unlock(&billing);
        return;
    }

    let out = Command::cargo_bin("lidc")
        .unwrap()
        .arg("--root")
        .arg(dir.path())
        .args(["fix", "--only", "spec-status-counts", "--apply"])
        .output()
        .unwrap();
    unlock(&billing);

    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(
            "Mark BILLING-001 implemented at docs/intent/billing/billing-specs.md:3 failed after 1 of 2 fixes were written (Mark AUTH-001 implemented at docs/intent/auth/auth-specs.md:3)"
        ),
        "{err}"
    );
    assert!(specs(dir.path()).contains("- [x] **AUTH-001**"));
}
