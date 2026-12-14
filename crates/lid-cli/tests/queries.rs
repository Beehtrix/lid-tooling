//! `lidc specs`, `next-id`, `refs`, `explain` and `impact`: exit codes,
//! text output and JSON shape on the urlshort fixture.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use assert_cmd::Command;
use predicates::str::contains;
use serde_json::Value;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/urlshort")
}

fn lidc(args: &[&str]) -> assert_cmd::assert::Assert {
    Command::cargo_bin("lidc")
        .unwrap()
        .arg("--root")
        .arg(fixture())
        .args(args)
        .assert()
}

fn json(args: &[&str]) -> Value {
    let mut all = vec!["--json"];
    all.extend(args);
    let out = lidc(&all).get_output().stdout.clone();
    serde_json::from_slice(&out).unwrap()
}

#[test]
fn specs_lists_every_spec_with_file_and_line() {
    let v = json(&["specs"]);
    let all = v.as_array().unwrap();
    assert_ne!(all.len(), 0, "no specs listed");
    for e in all {
        assert!(
            e["file"].as_str().unwrap().starts_with("docs/intent/"),
            "{e}"
        );
        assert!(e["line"].as_u64().unwrap() > 0);
        assert!(e["text"].is_string());
    }
    lidc(&["specs", "--prefix", "AUTH", "--no-text"])
        .success()
        .stdout(contains("AUTH-"));
}

#[test]
fn specs_rejects_bad_filters() {
    lidc(&["specs", "--segment", "nope"])
        .code(2)
        .stderr(contains("segment not found"));
    lidc(&["specs", "--status", "done"])
        .code(2)
        .stderr(contains("unknown status"));
    lidc(&["specs", "AUTH-999"])
        .code(2)
        .stderr(contains("spec not defined"));
    lidc(&["specs", "auth"])
        .code(2)
        .stderr(contains("invalid spec ID"));
}

#[test]
fn specs_empty_result_is_success() {
    let v = json(&["specs", "--prefix", "NOPE"]);
    assert_eq!(v, Value::Array(vec![]));
}

#[test]
fn next_id_prints_only_the_id() {
    let out = lidc(&["next-id", "auth"])
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(out).unwrap();
    assert!(text.trim().starts_with("AUTH-"), "{text}");
    assert_eq!(text.lines().count(), 1);
    lidc(&["next-id", "nope"]).code(2);
}

#[test]
fn refs_groups_by_id_and_validates_ids() {
    let v = json(&["refs", "AUTH-001"]);
    let entries = v.as_array().unwrap();
    assert_eq!(entries.len(), 1, "{v}");
    assert_eq!(entries[0]["id"], "AUTH-001");
    assert_eq!(entries[0]["defined"], true);
    lidc(&["refs", "AUTH-001"])
        .success()
        .stdout(contains("AUTH-001"));
    lidc(&["refs", "not-an-id"]).code(2);
    lidc(&["refs", "AUTH-001", "--kind", "bogus"]).code(2);
}

#[test]
fn explain_lists_and_explains_without_a_project() {
    Command::cargo_bin("lidc")
        .unwrap()
        .args(["explain"])
        .assert()
        .success()
        .stdout(contains("reverse-orphan"));
    Command::cargo_bin("lidc")
        .unwrap()
        .args(["explain", "coverage"])
        .assert()
        .success()
        .stdout(contains("**Fix:**"));
    Command::cargo_bin("lidc")
        .unwrap()
        .args(["explain", "nope"])
        .assert()
        .code(2)
        .stderr(contains("valid checks: schema"));
}

#[test]
fn impact_reads_stdin_and_lists_unmapped() {
    let v = {
        let out = Command::cargo_bin("lidc")
            .unwrap()
            .arg("--root")
            .arg(fixture())
            .args(["--json", "impact", "-"])
            .write_stdin("AGENTS.md\n\nnope.rs\n")
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice::<Value>(&out).unwrap()
    };
    assert_eq!(v["unmapped"], serde_json::json!(["AGENTS.md", "nope.rs"]));
    lidc(&["impact", "nope.rs"])
        .success()
        .stdout(contains("unmapped:   nope.rs"));
}

/// A schema-1 project whose `auth` and `billing` arrow docs both list one
/// specs file: impact names both segments.
// @spec CLI-016
#[test]
fn impact_in_a_schema_1_project_names_every_segment_listing_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (rel, text) in [
        (
            "docs/arrows/index.yaml",
            "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n  billing:\n    status: MAPPED\n    detail: billing.md\n",
        ),
        (
            "docs/arrows/auth.md",
            "## References\n\n### EARS\n- `docs/specs/shared.md`\n",
        ),
        (
            "docs/arrows/billing.md",
            "## References\n\n### EARS\n- `docs/specs/shared.md`\n",
        ),
        (
            "docs/specs/shared.md",
            "# shared\n\n- [x] **SHARED-001**: The system shall share.\n",
        ),
    ] {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    let out = Command::cargo_bin("lidc")
        .unwrap()
        .arg("--root")
        .arg(root)
        .args(["--json", "impact", "docs/specs/shared.md"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["segments"], serde_json::json!(["auth", "billing"]));
    assert_eq!(
        v["files"][0]["segments"],
        serde_json::json!(["auth", "billing"])
    );
}
