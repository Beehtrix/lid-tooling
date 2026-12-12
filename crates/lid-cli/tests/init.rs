//! Integration tests for `lidc init`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

use assert_cmd::Command;
use predicates::str::contains;

#[test]
fn init_creates_expected_files() {
    let dir = tempfile::tempdir().unwrap();

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["--root", dir.path().to_str().unwrap(), "init"])
        .assert()
        .success()
        .stdout(contains("Initialized LID project"));

    assert!(dir.path().join("docs/arrows/index.yaml").exists());
    assert!(dir.path().join("docs/arrows/core/overview.md").exists());
    assert!(dir.path().join("docs/intent").is_dir());

    let index = fs::read_to_string(dir.path().join("docs/arrows/index.yaml")).unwrap();
    assert!(index.contains("schema_version: 2"));
    assert!(index.contains("core:"));
    assert!(index.contains("UNMAPPED"));

    let agents = fs::read_to_string(dir.path().join("AGENTS.md")).unwrap();
    assert!(agents.contains("- Version: 1.4.7"));
    assert!(agents.contains("## Linked-Intent Development (MANDATORY)"));
    assert!(agents.contains("| Arrow of intent overlay |"));
    assert!(agents.contains("Memory vs. intent."));
    assert!(dir.path().join("CLAUDE.md").exists());
}

#[test]
fn init_custom_segment_name() {
    let dir = tempfile::tempdir().unwrap();

    Command::cargo_bin("lidc")
        .unwrap()
        .args([
            "--root",
            dir.path().to_str().unwrap(),
            "init",
            "--segment",
            "billing",
        ])
        .assert()
        .success();

    let index = fs::read_to_string(dir.path().join("docs/arrows/index.yaml")).unwrap();
    assert!(index.contains("billing:"));
    assert!(dir.path().join("docs/arrows/billing/overview.md").exists());
}

#[test]
fn init_fails_if_project_already_exists() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("docs/arrows")).unwrap();
    fs::write(
        dir.path().join("docs/arrows/index.yaml"),
        "schema_version: 2\narrows: {}\n",
    )
    .unwrap();

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["--root", dir.path().to_str().unwrap(), "init"])
        .assert()
        .code(2)
        .stderr(contains("already exists"));
}

#[test]
fn init_then_check_passes() {
    let dir = tempfile::tempdir().unwrap();

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["--root", dir.path().to_str().unwrap(), "init"])
        .assert()
        .success();

    // A freshly initialised project must pass coherence checks.
    Command::cargo_bin("lidc")
        .unwrap()
        .args(["--root", dir.path().to_str().unwrap(), "check"])
        .assert()
        .success();
}

fn init_project(dir: &std::path::Path) {
    Command::cargo_bin("lidc")
        .unwrap()
        .args(["--root", dir.to_str().unwrap(), "init", "--segment", "demo"])
        .assert()
        .success();
}

fn check_json(dir: &std::path::Path) -> (Option<i32>, serde_json::Value) {
    let output = Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--json", "--root"])
        .arg(dir)
        .output()
        .unwrap();
    (
        output.status.code(),
        serde_json::from_slice(&output.stdout).unwrap(),
    )
}

#[test]
fn rows_added_to_the_scaffolded_decisions_table_are_read_by_check() {
    let dir = tempfile::tempdir().unwrap();
    init_project(dir.path());
    let design = dir.path().join("docs/intent/demo/demo-design.md");
    let mut content = fs::read_to_string(&design).unwrap();
    content.push_str("| Store | Redis | Postgres | latency |\n");
    fs::write(&design, content).unwrap();

    let (code, v) = check_json(dir.path());

    assert_eq!(code, Some(0), "{v}");
    assert_eq!(v["findings"].as_array().unwrap().len(), 0, "{v}");
}

#[test]
fn fresh_init_reports_only_an_info_about_empty_decisions() {
    let dir = tempfile::tempdir().unwrap();
    init_project(dir.path());

    let (code, v) = check_json(dir.path());

    assert_eq!(code, Some(0), "{v}");
    let findings = v["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1, "{v}");
    assert_eq!(findings[0]["check"], "lld-decisions", "{v}");
    // A header-only table is a scaffold, not a gap: info, so a fresh project
    // passes `--fail-on warning` (see `every_accepted_init_passes_its_own_gate`).
    assert_eq!(findings[0]["severity"], "info", "{v}");
}

fn init_stdout(dir: &std::path::Path) -> String {
    let out = Command::cargo_bin("lidc")
        .unwrap()
        .args(["--root", dir.to_str().unwrap(), "init"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// Split `lidc init` output into its "Created:" and "Kept (already existed):"
/// sections, so an assertion cannot pass by matching the wrong one.
fn sections(stdout: &str) -> (String, String) {
    let created_start = stdout.find("Created:").unwrap();
    let next_start = stdout.find("Next:").unwrap();
    let body = &stdout[created_start..next_start];
    match body.find("Kept (already existed):") {
        Some(k) => (body[..k].to_owned(), body[k..].to_owned()),
        None => (body.to_owned(), String::new()),
    }
}

#[test]
fn init_reports_an_existing_agents_md_as_kept() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "my agents\n").unwrap();

    let stdout = init_stdout(dir.path());
    let (created, kept) = sections(&stdout);

    let row = |section: &str, path: &str| {
        section
            .lines()
            .find(|l| l.trim_start().starts_with(path))
            .map(str::to_owned)
    };
    assert_eq!(row(&created, "AGENTS.md"), None, "{stdout}");
    assert!(
        row(&kept, "AGENTS.md")
            .unwrap()
            .ends_with("left unchanged; LID block not added"),
        "{stdout}"
    );
    assert!(row(&created, "CLAUDE.md").is_some(), "{stdout}");
    assert!(
        !stdout.contains("add project context above the LID block"),
        "{stdout}"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("AGENTS.md")).unwrap(),
        "my agents\n"
    );
}

// @spec CLI-032
#[test]
fn init_reports_an_agents_md_that_has_the_lid_block() {
    let dir = tempfile::tempdir().unwrap();
    init_stdout(dir.path());
    fs::remove_file(dir.path().join("docs/arrows/index.yaml")).unwrap();
    let agents = fs::read_to_string(dir.path().join("AGENTS.md")).unwrap();

    let stdout = init_stdout(dir.path());
    let (_, kept) = sections(&stdout);

    let row = kept
        .lines()
        .find(|l| l.trim_start().starts_with("AGENTS.md"))
        .unwrap();
    assert!(
        row.ends_with("left unchanged; already has the LID block"),
        "{stdout}"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("AGENTS.md")).unwrap(),
        agents
    );
}

#[test]
fn init_reports_existing_intent_files_as_kept() {
    let dir = tempfile::tempdir().unwrap();
    let intent = dir.path().join("docs/intent/core");
    fs::create_dir_all(&intent).unwrap();
    fs::write(intent.join("core-specs.md"), "mine\n").unwrap();

    let stdout = init_stdout(dir.path());
    let (created, kept) = sections(&stdout);

    assert!(kept.contains("docs/intent/core/core-specs.md"), "{stdout}");
    assert!(!created.contains("core-specs.md"), "{stdout}");
    assert!(
        created.contains("docs/intent/core/core-design.md"),
        "{stdout}"
    );
    assert_eq!(
        fs::read_to_string(intent.join("core-specs.md")).unwrap(),
        "mine\n"
    );
}

#[test]
fn init_reports_an_existing_arrow_doc_as_kept() {
    let dir = tempfile::tempdir().unwrap();
    let arrows = dir.path().join("docs/arrows/core");
    fs::create_dir_all(&arrows).unwrap();
    fs::write(arrows.join("overview.md"), "# Arrow: core\n").unwrap();

    let stdout = init_stdout(dir.path());
    let (created, kept) = sections(&stdout);

    assert!(kept.contains("docs/arrows/core/overview.md"), "{stdout}");
    assert!(!created.contains("overview.md"), "{stdout}");
    assert!(created.contains("docs/arrows/index.yaml"), "{stdout}");
}

#[test]
fn init_reports_an_existing_claude_md_as_kept() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("CLAUDE.md"), "mine\n").unwrap();

    let stdout = init_stdout(dir.path());
    let (created, kept) = sections(&stdout);

    let kept_row = kept
        .lines()
        .find(|l| l.trim_start().starts_with("CLAUDE.md"))
        .expect("CLAUDE.md row in the kept section");
    assert!(!kept_row.contains("symlink"), "{stdout}");
    assert!(!kept_row.contains("imports"), "{stdout}");
    assert!(
        !created
            .lines()
            .any(|l| l.trim_start().starts_with("CLAUDE.md")),
        "{stdout}"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap(),
        "mine\n"
    );
}

#[test]
fn init_reports_an_existing_design_doc_as_kept() {
    let dir = tempfile::tempdir().unwrap();
    let intent = dir.path().join("docs/intent/core");
    fs::create_dir_all(&intent).unwrap();
    fs::write(intent.join("core-design.md"), "mine\n").unwrap();

    let stdout = init_stdout(dir.path());
    let (created, kept) = sections(&stdout);

    assert!(kept.contains("docs/intent/core/core-design.md"), "{stdout}");
    assert!(!created.contains("core-design.md"), "{stdout}");
    assert!(
        created.contains("docs/intent/core/core-specs.md"),
        "{stdout}"
    );
}

#[test]
fn fresh_init_lists_all_six_files_as_created() {
    let dir = tempfile::tempdir().unwrap();

    let stdout = init_stdout(dir.path());
    let (created, kept) = sections(&stdout);

    assert_eq!(kept, "", "{stdout}");
    for path in [
        "docs/arrows/index.yaml",
        "docs/arrows/core/overview.md",
        "docs/intent/core/core-specs.md",
        "docs/intent/core/core-design.md",
        "AGENTS.md",
        "CLAUDE.md",
    ] {
        assert!(created.contains(path), "{path} missing from:\n{stdout}");
    }
    #[cfg(unix)]
    assert!(created.contains("symlink → AGENTS.md"), "{stdout}");
    #[cfg(not(unix))]
    assert!(created.contains("imports AGENTS.md"), "{stdout}");
    assert!(
        stdout.contains("add project context above the LID block"),
        "{stdout}"
    );
}

#[test]
fn init_output_aligns_every_description_in_one_column() {
    let dir = tempfile::tempdir().unwrap();

    let stdout = init_stdout(dir.path());
    let (created, _) = sections(&stdout);
    let index_col = created
        .lines()
        .find(|l| l.contains("docs/arrows/index.yaml"))
        .and_then(|l| l.find("schema v2"))
        .unwrap();
    let arrow_col = created
        .lines()
        .find(|l| l.contains("overview.md"))
        .and_then(|l| l.find("stub arrow document"))
        .unwrap();

    assert_eq!(index_col, 39, "{stdout}");
    assert_eq!(arrow_col, 39, "{stdout}");
}

#[test]
fn init_aligns_descriptions_for_a_long_segment() {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::cargo_bin("lidc")
        .unwrap()
        .args([
            "--root",
            dir.path().to_str().unwrap(),
            "init",
            "--segment",
            "payment-gateway",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    let col = |needle: &str| {
        stdout
            .lines()
            .find_map(|l| l.find(needle))
            .expect("description column in the init output")
    };

    assert_eq!(col("schema v2"), col("stub arrow document"), "{stdout}");
}

// @spec CLI-018
#[test]
fn init_refuses_ids_that_would_not_load() {
    for (flag, value) in [
        ("--segment", "core-"),
        ("--segment", "Core"),
        ("--segment", "2fa"),
        ("--spec-prefix", "auth"),
        ("--spec-prefix", "AUTH-"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        assert_cmd::Command::cargo_bin("lidc")
            .unwrap()
            .args(["init", flag, value])
            .current_dir(dir.path())
            .assert()
            .code(2);
        assert!(
            !dir.path().join("docs").exists(),
            "{flag} {value}: wrote files before refusing"
        );
    }
}

#[test]
fn a_segment_whose_derived_prefix_is_invalid_is_blamed_on_the_segment() {
    let dir = tempfile::tempdir().unwrap();
    let out = assert_cmd::Command::cargo_bin("lidc")
        .unwrap()
        .args(["init", "--segment", "a--b"])
        .current_dir(dir.path())
        .assert()
        .code(2)
        .stderr(contains("--segment 'a--b'"))
        .get_output()
        .stderr
        .clone();
    let stderr = String::from_utf8(out).unwrap();
    assert!(
        !stderr.contains("invalid --spec-prefix"),
        "blames a flag the user never passed: {stderr}"
    );
    assert!(stderr.contains("pass --spec-prefix"), "{stderr}");
    assert!(!dir.path().join("docs").exists());
}

// @spec CLI-017
#[test]
fn every_accepted_init_passes_its_own_gate() {
    for segment in ["core", "payment-gateway", "v2-api"] {
        let dir = tempfile::tempdir().unwrap();
        assert_cmd::Command::cargo_bin("lidc")
            .unwrap()
            .args(["init", "--segment", segment])
            .current_dir(dir.path())
            .assert()
            .success();
        assert_cmd::Command::cargo_bin("lidc")
            .unwrap()
            .args(["check", "--fail-on", "warning"])
            .current_dir(dir.path())
            .assert()
            .code(0);
    }
}

#[test]
fn init_can_be_retried_after_a_failed_step() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("docs")).unwrap();
    fs::write(dir.path().join("docs/intent"), "not a directory").unwrap();

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["--root", dir.path().to_str().unwrap(), "init"])
        .assert()
        .failure();
    assert!(!dir.path().join("docs/arrows/index.yaml").exists());

    fs::remove_file(dir.path().join("docs/intent")).unwrap();
    Command::cargo_bin("lidc")
        .unwrap()
        .args(["--root", dir.path().to_str().unwrap(), "init"])
        .assert()
        .success();
    assert!(dir.path().join("docs/intent/core/core-specs.md").exists());
}

fn json_stdout(out: &std::process::Output) -> serde_json::Value {
    serde_json::from_slice(&out.stdout).expect("stdout is JSON")
}

#[test]
fn json_init_reports_created_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "# Mine\n").unwrap();

    let out = Command::cargo_bin("lidc")
        .unwrap()
        .args(["--json", "--root", dir.path().to_str().unwrap(), "init"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let v = json_stdout(&out);
    let obj = v.as_object().unwrap();
    let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["files_created", "files_kept", "root", "segment"]);
    assert_eq!(v["segment"], "core");
    assert_eq!(v["files_kept"], serde_json::json!(["AGENTS.md"]));
    let created = v["files_created"].as_array().unwrap();
    assert_eq!(created.len(), 5);
    assert!(created.iter().any(|p| p == "docs/arrows/index.yaml"));
}

#[test]
fn json_init_root_is_absolute() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("proj")).unwrap();

    let out = Command::cargo_bin("lidc")
        .unwrap()
        .args(["--json", "--root", "./proj", "init"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(out.status.success());
    let v = json_stdout(&out);
    let root = std::path::PathBuf::from(v["root"].as_str().unwrap());
    assert!(
        root.is_absolute(),
        "root is not absolute: {}",
        root.display()
    );
    assert_eq!(root, fs::canonicalize(dir.path().join("proj")).unwrap());
}

#[test]
fn json_init_fails_if_project_already_exists() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap();
    Command::cargo_bin("lidc")
        .unwrap()
        .args(["--root", root, "init"])
        .assert()
        .success();

    let out = Command::cargo_bin("lidc")
        .unwrap()
        .args(["--json", "--root", root, "init"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        out.stderr.is_empty(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("already exists")
    );
}
