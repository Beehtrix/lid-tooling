//! Integration tests for `lidc check`.
//!
//! Each test creates a tempdir with a minimal LID-shaped layout and
//! invokes the binary via `assert_cmd`, asserting on exit codes and
//! stdout/stderr predicates. These tests exercise the full pipeline:
//! clap parsing, `LidRepo::discover`, every check in `default_checks`,
//! and the plaintext renderer.

#![allow(clippy::unwrap_used, clippy::expect_used)] // tests

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use predicates::str::contains;

/// Write a minimal `schema_version: 2` LID layout under `root`.
/// Intent documents live under `docs/intent/auth/` (node-as-folder convention).
/// The optional `extra_yaml` is appended to `index.yaml`.
fn make_minimal_repo(root: &Path, extra_yaml: &str) {
    fs::create_dir_all(root.join("docs/arrows")).unwrap();
    fs::create_dir_all(root.join("docs/intent/auth")).unwrap();

    let mut index = String::from(
        "\
schema_version: 2
arrows:
  auth:
    status: MAPPED
    detail: auth.md
    blocks: []
    blockedBy: []
",
    );
    index.push_str(extra_yaml);
    fs::write(root.join("docs/arrows/index.yaml"), index).unwrap();

    fs::write(
        root.join("docs/arrows/auth.md"),
        "# Arrow: auth\n\n## References\n\n### LLD\n- docs/intent/auth/auth-design.md\n\n### EARS\n- docs/intent/auth/auth-specs.md\n",
    )
    .unwrap();
    fs::write(
        root.join("docs/intent/auth/auth-design.md"),
        "\
# Design: auth

Some prose.

## Decisions & Alternatives

| Decision | Chosen | Alternatives | Rationale |
| --- | --- | --- | --- |
| Session store | Redis | Memcached | Latency |
",
    )
    .unwrap();
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n",
    )
    .unwrap();

    // The `[x]` spec needs a test citation to satisfy `CoverageCheck`.
    fs::create_dir_all(root.join("tests")).unwrap();
    fs::write(
        root.join("tests/auth.test.ts"),
        "// @spec AUTH-001\nit('logs in', () => {});\n",
    )
    .unwrap();
}

/// The spec cited only from `evals/`, and every check's name in the output.
fn check_with_eval_citations(eval_yaml: &str) -> (Option<i32>, Vec<String>, serde_json::Value) {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");
    fs::remove_file(dir.path().join("tests/auth.test.ts")).unwrap();
    fs::create_dir_all(dir.path().join("evals/c1")).unwrap();
    fs::write(dir.path().join("evals/c1/case.yaml"), eval_yaml).unwrap();

    let output = Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--json", "--root"])
        .arg(dir.path())
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let checks = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["check"].as_str().unwrap().to_owned())
        .collect();
    (output.status.code(), checks, v)
}

#[test]
fn a_spec_cited_from_an_eval_file_is_covered() {
    let (code, checks, v) = check_with_eval_citations("# @spec AUTH-001\ninput: hi\n");
    assert_eq!(checks, Vec::<String>::new(), "{v}");
    assert_eq!(code, Some(0));
}

#[test]
fn an_undefined_id_in_an_eval_file_is_a_reverse_orphan() {
    let (code, checks, v) =
        check_with_eval_citations("# @spec AUTH-001\n# @spec AUTH-999\ninput: hi\n");
    assert_eq!(checks, vec!["reverse-orphan".to_owned()], "{v}");
    assert!(
        v["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("AUTH-999"),
        "{v}"
    );
    assert_eq!(code, Some(1));
}

/// Runs `lidc check` on a repo whose only citation of the `[x]` spec is in
/// `checks/smoke.sh`, with `extra_refs` appended to the arrow doc.
fn coverage_checks_with_smoke_test(extra_refs: &str) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");
    fs::remove_file(dir.path().join("tests/auth.test.ts")).unwrap();
    fs::create_dir_all(dir.path().join("checks")).unwrap();
    fs::write(dir.path().join("checks/smoke.sh"), "# @spec AUTH-001\n").unwrap();
    let arrow = dir.path().join("docs/arrows/auth.md");
    let mut content = fs::read_to_string(&arrow).unwrap();
    content.push_str(extra_refs);
    fs::write(&arrow, content).unwrap();

    let output = Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--json", "--root"])
        .arg(dir.path())
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["check"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_test_listed_in_the_arrow_doc_covers_its_spec() {
    assert_eq!(
        coverage_checks_with_smoke_test(""),
        vec!["coverage".to_owned()]
    );
    assert_eq!(
        coverage_checks_with_smoke_test("\n### Tests / Build checks\n- `checks/smoke.sh`\n"),
        Vec::<String>::new()
    );
}

#[test]
fn check_succeeds_on_clean_repo() {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--root"])
        .arg(dir.path())
        .assert()
        .success()
        .stdout(contains("no findings"));
}

#[test]
fn check_reports_schema_error_with_exit_one() {
    let dir = tempfile::tempdir().unwrap();
    // Reference a segment that doesn't exist in `arrows:`.
    make_minimal_repo(
        dir.path(),
        "  session:\n    status: MAPPED\n    detail: session.md\n    blocks: [phantom-segment]\n    blockedBy: []\n",
    );
    // session.md needs to exist to avoid an unrelated "detail not found".
    fs::write(
        dir.path().join("docs/arrows/session.md"),
        "# Arrow: session\n",
    )
    .unwrap();

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stdout(contains("phantom-segment"));
}

// @spec CORE-039
#[test]
fn index_repair_is_reported_at_its_line_unless_only_leaves_schema_out() {
    use predicates::prelude::PredicateBooleanExt;
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");
    let index = dir.path().join("docs/arrows/index.yaml");
    let text = fs::read_to_string(&index).unwrap();
    fs::write(&index, text.replace("status: MAPPED", "status: BOGUS")).unwrap();

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stdout(contains("docs/arrows/index.yaml:4"))
        .stdout(contains("BOGUS"));
    // `--only` is an explicit choice of checks: leaving `schema` out leaves
    // its repair reports out too.
    Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--only", "coverage", "--root"])
        .arg(dir.path())
        .assert()
        .stdout(contains("BOGUS").not());
}

// @spec CORE-036
#[test]
fn malformed_next_fails_check_and_next_id() {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");
    fs::write(
        dir.path().join("docs/intent/auth/auth-specs.md"),
        "---\nnext: 43 # keep\n---\n# auth\n\n- [x] **AUTH-001**: ok.\n",
    )
    .unwrap();

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stdout(contains("spec-id-format"))
        .stdout(contains("auth-specs.md:2"))
        .stdout(contains("`next:` is `43 # keep`"));
    Command::cargo_bin("lidc")
        .unwrap()
        .arg("--root")
        .arg(dir.path())
        .args(["next-id", "auth"])
        .assert()
        .code(2)
        .stderr(contains("`43 # keep`, not a whole number"));
}

#[test]
fn malformed_spec_id_is_a_finding_not_a_load_error() {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");
    let specs = dir.path().join("docs/intent/auth/auth-specs.md");
    let mut content = fs::read_to_string(&specs).unwrap();
    content.push_str("- [ ] **AUTH-ABC**: x\n");
    fs::write(&specs, content).unwrap();

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stdout(contains("spec-id-format"))
        .stdout(contains("AUTH-ABC"))
        .stdout(contains("at least one digit"));
}

#[test]
fn near_miss_spec_line_is_an_error_at_its_line_and_not_a_duplicate() {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");
    let specs = dir.path().join("docs/intent/auth/auth-specs.md");
    let mut content = fs::read_to_string(&specs).unwrap();
    content.push_str("  - [x] **AUTH-001**: indented copy of an existing spec\n");
    fs::write(&specs, content).unwrap();

    let output = Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--json", "--root"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "stdout={:?}", output.stdout);
    let v: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(v["summary"]["findings"], 1, "{v}");
    let f = &v["findings"][0];
    assert_eq!(f["check"], "spec-id-format");
    assert_eq!(f["severity"], "error");
    assert_eq!(
        f["message"],
        "malformed spec line: the line is indented; it is not loaded as a spec"
    );
    assert_eq!(f["location"]["line"], 4);
    assert!(
        f["location"]["path"]
            .as_str()
            .unwrap()
            .ends_with("auth-specs.md"),
        "{f}"
    );
}

#[test]
fn a_variant_reference_heading_is_checked_not_reported_as_unrecognised() {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");
    let arrow = dir.path().join("docs/arrows/auth.md");
    let mut content = fs::read_to_string(&arrow).unwrap();
    content.push_str("\n### Tests / Evals\n- evals/missing.json\n");
    fs::write(&arrow, content).unwrap();

    let output = Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--json", "--root"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "stdout={:?}", output.stdout);
    let v: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let checks: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["check"].as_str().unwrap())
        .collect();
    assert_eq!(checks, vec!["reference-coherence"], "{v}");
    let message = v["findings"][0]["message"].as_str().unwrap();
    assert!(message.contains("evals/missing.json"), "{message}");
}

#[test]
fn check_reports_reverse_orphan_with_exit_one() {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");
    // Add a source file citing a spec that doesn't exist.
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(
        dir.path().join("src/auth.rs"),
        "// @spec AUTH-999\nfn login() {}\n",
    )
    .unwrap();

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stdout(contains("AUTH-999"));
}

#[test]
fn check_json_output_parses_and_carries_summary() {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");
    // Plant a reverse-orphan so the output has a non-trivial finding.
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(
        dir.path().join("src/auth.rs"),
        "// @spec AUTH-999\nfn login() {}\n",
    )
    .unwrap();

    let output = Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--json", "--root"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "stdout={:?}", output.stdout);
    let body = std::str::from_utf8(&output.stdout).unwrap();
    let v: serde_json::Value = serde_json::from_str(body).expect("stdout must be valid JSON");
    assert!(v["tool"]["name"].is_string());
    assert_eq!(v["summary"]["findings"], 1);
    assert_eq!(v["summary"]["by_check"]["reverse-orphan"], 1);
    assert_eq!(v["findings"][0]["spec"], "AUTH-999");
}

#[test]
fn json_usage_error_is_json() {
    let out = Command::cargo_bin("lidc")
        .unwrap()
        .args(["--json", "check", "--bogus"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        out.stderr.is_empty(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(v["error"]["message"].as_str().unwrap().contains("--bogus"));
}

#[test]
fn check_exits_two_when_no_lid_repo_present() {
    let dir = tempfile::tempdir().unwrap();

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--root"])
        .arg(dir.path())
        .assert()
        .code(2)
        .stderr(contains("LID repo"));
}

#[test]
fn only_filter_runs_just_the_listed_check() {
    let dir = tempfile::tempdir().unwrap();
    // This layout has a reverse orphan (caught by reverse-orphan) but no
    // schema or reference issues. `--only schema` should report nothing.
    make_minimal_repo(dir.path(), "");
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(
        dir.path().join("src/auth.rs"),
        "// @spec AUTH-999\nfn login() {}\n",
    )
    .unwrap();

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--only", "schema", "--root"])
        .arg(dir.path())
        .assert()
        .success()
        .stdout(contains("no findings"));
}

#[test]
fn fail_on_warning_promotes_orphan_to_exit_one() {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");
    // Add a design doc that no arrow references — caught by `orphan`,
    // which is Warning severity.
    fs::create_dir_all(dir.path().join("docs/intent/lonely")).unwrap();
    fs::write(
        dir.path().join("docs/intent/lonely/lonely-design.md"),
        "# Design: lonely\n\n## Decisions & Alternatives\n\n| Decision | Chosen | Alternatives | Rationale |\n| --- | --- | --- | --- |\n| Foo | Bar | Baz | Qux |\n",
    )
    .unwrap();

    // Default `--fail-on error` => exit 0 (only a Warning present).
    Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--root"])
        .arg(dir.path())
        .assert()
        .success();

    // `--fail-on warning` => exit 1.
    Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--fail-on", "warning", "--root"])
        .arg(dir.path())
        .assert()
        .code(1);
}

#[test]
fn check_exits_two_on_unsupported_schema_version() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("docs/arrows")).unwrap();
    fs::write(
        dir.path().join("docs/arrows/index.yaml"),
        "schema_version: 3\narrows: {}\n",
    )
    .unwrap();

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--root"])
        .arg(dir.path())
        .assert()
        .code(2)
        .stderr(contains("schema_version 3 is not supported"))
        .stderr(contains("supported: [1, 2]"));
}

#[test]
fn invalid_only_value_exits_two_with_helpful_error() {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--only", "bogus-check", "--root"])
        .arg(dir.path())
        .assert()
        .code(2)
        .stderr(contains("bogus-check"));
}

/// Build a minimal three-level deep LID layout under `root`.
///
/// Hierarchy: `checkout` → `payment` → `gateway`
///
/// Each node has its own subfolder under `docs/intent/` mirroring the
/// recursive node-as-folder convention from LID 1.2.0 §3.
fn make_depth3_repo(root: &Path) {
    fs::create_dir_all(root.join("docs/arrows/checkout/payment")).unwrap();
    fs::create_dir_all(root.join("docs/intent/checkout/payment/gateway")).unwrap();

    fs::write(
        root.join("docs/arrows/index.yaml"),
        "\
schema_version: 2
arrows:
  checkout:
    status: MAPPED
    detail: checkout.md
    children: [payment]
    blocks: []
    blockedBy: []
  payment:
    status: MAPPED
    parent: checkout
    detail: checkout/payment.md
    children: [gateway]
    blocks: []
    blockedBy: []
  gateway:
    status: MAPPED
    parent: payment
    detail: checkout/payment/gateway.md
    blocks: []
    blockedBy: []
",
    )
    .unwrap();

    fs::write(
        root.join("docs/arrows/checkout.md"),
        "# Arrow: checkout\n\n## References\n\n### LLD\n- docs/intent/checkout/checkout-design.md\n",
    )
    .unwrap();
    fs::write(
        root.join("docs/arrows/checkout/payment.md"),
        "# Arrow: payment\n\n## References\n\n### LLD\n- docs/intent/checkout/payment/payment-design.md\n\n### EARS\n- docs/intent/checkout/payment/payment-specs.md\n",
    )
    .unwrap();
    fs::write(
        root.join("docs/arrows/checkout/payment/gateway.md"),
        "# Arrow: gateway\n\n## References\n\n### LLD\n- docs/intent/checkout/payment/gateway/gateway-design.md\n\n### EARS\n- docs/intent/checkout/payment/gateway/gateway-specs.md\n",
    )
    .unwrap();

    fs::write(
        root.join("docs/intent/checkout/checkout-design.md"),
        "\
# Design: checkout

## Decisions & Alternatives

| Decision | Chosen | Alternatives | Rationale |
| --- | --- | --- | --- |
| Decomposition | Split into payment module | Monolith | Separation of concerns |
",
    )
    .unwrap();

    fs::write(
        root.join("docs/intent/checkout/payment/payment-design.md"),
        "\
# Design: payment

## Decisions & Alternatives

| Decision | Chosen | Alternatives | Rationale |
| --- | --- | --- | --- |
| Payment provider | Stripe | PayPal | Better API |
",
    )
    .unwrap();
    fs::write(
        root.join("docs/intent/checkout/payment/payment-specs.md"),
        "---\nprefix: CHECKOUT-PAYMENT\n---\n\n# payment specs\n\n- [ ] **CHECKOUT-PAYMENT-001**: The system shall process payments.\n",
    )
    .unwrap();

    fs::write(
        root.join("docs/intent/checkout/payment/gateway/gateway-design.md"),
        "\
# Design: gateway

## Decisions & Alternatives

| Decision | Chosen | Alternatives | Rationale |
| --- | --- | --- | --- |
| Gateway protocol | REST | gRPC | Broader ecosystem support |
",
    )
    .unwrap();
    fs::write(
        root.join("docs/intent/checkout/payment/gateway/gateway-specs.md"),
        "---\nprefix: CHECKOUT-PAYMENT-GATEWAY\n---\n\n# gateway specs\n\n- [ ] **CHECKOUT-PAYMENT-GATEWAY-001**: The system shall route requests to the gateway.\n",
    )
    .unwrap();
}

#[test]
fn depth3_clean_tree_produces_no_errors() {
    let dir = tempfile::tempdir().unwrap();
    make_depth3_repo(dir.path());

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--root"])
        .arg(dir.path())
        .assert()
        .success()
        .stdout(contains("no findings"));
}

#[test]
fn depth3_orphan_design_doc_is_detected() {
    let dir = tempfile::tempdir().unwrap();
    make_depth3_repo(dir.path());
    // Plant an unreferenced design doc three levels deep.
    fs::write(
        dir.path()
            .join("docs/intent/checkout/payment/gateway/stale-design.md"),
        "\
# Design: stale

## Decisions & Alternatives

| Decision | Chosen | Alternatives | Rationale |
| --- | --- | --- | --- |
| Stale | Yes | No | Testing |
",
    )
    .unwrap();

    Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--fail-on", "warning", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stdout(contains("stale-design.md"));
}

#[test]
fn depth3_incorrect_spec_prefix_is_warned() {
    let dir = tempfile::tempdir().unwrap();
    make_depth3_repo(dir.path());
    // Overwrite the gateway specs with the wrong prefix.
    fs::write(
        dir.path()
            .join("docs/intent/checkout/payment/gateway/gateway-specs.md"),
        "---\nprefix: WRONG\n---\n\n# gateway specs\n\n- [ ] **WRONG-001**: stub.\n",
    )
    .unwrap();

    let output = Command::cargo_bin("lidc")
        .unwrap()
        .args([
            "check",
            "--json",
            "--only",
            "path-coherent-prefix",
            "--root",
        ])
        .arg(dir.path())
        .output()
        .unwrap();

    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["summary"]["findings"].as_u64().unwrap(),
        1,
        "expected one path-coherent-prefix warning for wrong prefix: {}",
        serde_json::to_string_pretty(&report["findings"]).unwrap_or_default()
    );
    let msg = report["findings"][0]["message"].as_str().unwrap();
    assert!(
        msg.contains("WRONG"),
        "message should name the wrong prefix: {msg}"
    );
    assert!(
        msg.contains("CHECKOUT-PAYMENT-GATEWAY"),
        "message should name the expected prefix: {msg}"
    );
}

#[test]
fn misplaced_ears_flags_spec_lines_in_design_doc_and_root_hld() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_minimal_repo(root, "");
    let design = root.join("docs/intent/auth/auth-design.md");
    let mut text = fs::read_to_string(&design).unwrap();
    text.push_str("\n- [x] **AUTH-002**: The system shall rate-limit logins.\n");
    fs::write(&design, text).unwrap();
    fs::write(
        root.join("docs/high-level-design.md"),
        "# HLD\n\n- [ ] **APP-001**: The system shall exist.\n",
    )
    .unwrap();

    let output = Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--json", "--only", "misplaced-ears", "--root"])
        .arg(root)
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "warnings must not fail the default gate"
    );

    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let messages: Vec<&str> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            assert_eq!(f["check"], "misplaced-ears");
            assert_eq!(f["severity"], "warning");
            f["message"].as_str().unwrap()
        })
        .collect();
    assert_eq!(
        messages,
        vec![
            "auth: misplaced EARS — AUTH-002 defined in docs/intent/auth/auth-design.md (line 11); suggest extracting to docs/intent/auth/auth-specs.md",
            "root: misplaced EARS — APP-001 defined in docs/high-level-design.md (line 3); suggest extracting to the specs file of the node that owns it (`docs/intent/<node>/<node>-specs.md`)",
        ]
    );
}

#[test]
fn misplaced_ears_ignores_spec_lines_in_decision_docs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_minimal_repo(root, "");
    let line = "- [x] **AUTH-009**: The system shall do Y.\n";
    fs::create_dir_all(root.join("docs/decisions")).unwrap();
    fs::write(
        root.join("docs/decisions/0001-x.md"),
        format!("# X\n\n{line}"),
    )
    .unwrap();
    fs::create_dir_all(root.join("docs/intent/auth/decisions")).unwrap();
    fs::write(
        root.join("docs/intent/auth/decisions/token.md"),
        format!("# Token\n\n{line}"),
    )
    .unwrap();

    let output = Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--json", "--only", "misplaced-ears", "--root"])
        .arg(root)
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["summary"]["findings"].as_u64().unwrap(),
        0,
        "got: {}",
        report["findings"]
    );
}

/// Runs `lidc check --json` on a repo whose only test citation is the JSON
/// file at `rel` with `content`. `specs` replaces the spec file's body.
/// Finding paths in the returned report are made relative to the repo.
fn check_with_json_file(rel: &str, content: &str, specs: &str) -> (Option<i32>, serde_json::Value) {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");
    fs::remove_file(dir.path().join("tests/auth.test.ts")).unwrap();
    fs::write(dir.path().join("docs/intent/auth/auth-specs.md"), specs).unwrap();
    let path = dir.path().join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, content).unwrap();

    let output = Command::cargo_bin("lidc")
        .unwrap()
        .args(["check", "--json", "--root"])
        .arg(dir.path())
        .output()
        .unwrap();
    let root = format!("{}/", dir.path().canonicalize().unwrap().display());
    let stdout = String::from_utf8(output.stdout).unwrap().replace(&root, "");
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    (output.status.code(), v)
}

/// `(check, spec, path:line)` for every finding.
fn finding_summary(v: &serde_json::Value) -> Vec<(String, String, String)> {
    v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["check"].as_str().unwrap().to_owned(),
                f["spec"].as_str().unwrap_or_default().to_owned(),
                format!(
                    "{}:{}",
                    f["location"]["path"].as_str().unwrap_or_default(),
                    f["location"]["line"]
                ),
            )
        })
        .collect()
}

const EVAL_JSON: &str = r#"{
  "evals": [
    {
      "assertions": [
        { "text": "logs in", "spec_ids": ["AUTH-001", "AUTH-999"] }
      ]
    }
  ]
}
"#;

fn s(check: &str, spec: &str, at: &str) -> (String, String, String) {
    (check.to_owned(), spec.to_owned(), at.to_owned())
}

#[test]
fn spec_ids_in_a_test_json_file_are_test_citations() {
    for rel in ["tests/evals.json", "evals/evals.json"] {
        let (code, v) = check_with_json_file(rel, EVAL_JSON, "# auth\n\n- [x] **AUTH-001**: ok.\n");
        assert_eq!(
            finding_summary(&v),
            vec![s("reverse-orphan", "AUTH-999", &format!("{rel}:5"))],
            "{rel}: {v}"
        );
        assert_eq!(code, Some(1), "{rel}");
    }
}

#[test]
fn spec_ids_outside_test_paths_cover_nothing_and_are_not_orphans() {
    let (code, v) = check_with_json_file(
        "data/evals.json",
        EVAL_JSON,
        "# auth\n\n- [x] **AUTH-001**: ok.\n",
    );
    assert_eq!(
        finding_summary(&v),
        vec![s(
            "coverage",
            "AUTH-001",
            "docs/intent/auth/auth-specs.md:3"
        )],
        "{v}"
    );
    assert_eq!(code, Some(0));
}

#[test]
fn spec_mentions_inside_json_strings_are_not_citations() {
    let json = r#"{
  "prompt": "// @spec AUTH-999\n// @spec AUTH-002",
  "assertions": [{ "spec_ids": ["AUTH-001"] }]
}
"#;
    let (code, v) = check_with_json_file(
        "tests/evals.json",
        json,
        "# auth\n\n- [x] **AUTH-001**: ok.\n- [x] **AUTH-002**: also.\n",
    );
    assert_eq!(
        finding_summary(&v),
        vec![s(
            "coverage",
            "AUTH-002",
            "docs/intent/auth/auth-specs.md:4"
        )],
        "{v}"
    );
    assert_eq!(code, Some(0));
}

#[test]
fn check_messages_name_citations_without_assuming_spec_comments() {
    let (_, v) = check_with_json_file(
        "tests/evals.json",
        r#"{"spec_ids": ["AUTH-999", "AUTH-002"]}"#,
        "# auth\n\n- [x] **AUTH-001**: ok.\n- [ ] **AUTH-002**: open.\n",
    );
    let messages: Vec<(&str, &str, &str)> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["check"].as_str().unwrap(),
                f["message"].as_str().unwrap(),
                f["remediation"].as_str().unwrap(),
            )
        })
        .collect();
    assert!(
        messages.contains(&(
            "coverage",
            "spec `AUTH-001` is marked [x] (implemented) but no test file cites it",
            "cite `AUTH-001` from a test that exercises this requirement: `@spec AUTH-001` in a comment, or `spec_ids` in an eval JSON file",
        )),
        "{v}"
    );
    assert!(
        messages.contains(&(
            "reverse-orphan",
            "`AUTH-999` is cited here but is not defined in any spec file",
            "either add `AUTH-999` to a spec file, delete the citation, or alias it to an existing spec",
        )),
        "{v}"
    );
    assert!(
        messages.iter().any(|(c, m, _)| *c == "spec-status-counts"
            && *m == "spec `AUTH-002` is marked [ ] (open) but is cited from code or tests — looks implemented"),
        "{v}"
    );
}

#[test]
fn a_load_error_names_its_cause_once() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("docs/arrows")).unwrap();
    fs::write(
        dir.path().join("docs/arrows/index.yaml"),
        "schema_version: 2\narrows:\n  - auth\n",
    )
    .unwrap();

    for json in [false, true] {
        let mut cmd = Command::cargo_bin("lidc").unwrap();
        cmd.arg("--root").arg(dir.path()).arg("check");
        if json {
            cmd.arg("--json");
        }
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        let text =
            String::from_utf8_lossy(if json { &out.stdout } else { &out.stderr }).into_owned();
        assert_eq!(text.matches("expected a map").count(), 1, "{text}");
        assert!(text.contains("line 3"), "{text}");
    }
}

fn check_with(root: &Path, extra: &[&str]) -> (Option<i32>, serde_json::Value) {
    let out = Command::cargo_bin("lidc")
        .unwrap()
        .arg("--root")
        .arg(root)
        .args(["--json", "check"])
        .args(extra)
        .output()
        .unwrap();
    (
        out.status.code(),
        serde_json::from_slice(&out.stdout).unwrap(),
    )
}

// @spec CLI-019
#[test]
fn a_baseline_gates_only_on_new_findings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_minimal_repo(root, "");
    fs::write(root.join("src.ts"), "// @spec AUTH-404\n").unwrap();
    let baseline = root.join("lid-baseline.json");
    let b = baseline.to_str().unwrap();

    let (code, v) = check_with(root, &["--write-baseline", b]);
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(v["baseline"]["findings"], 1, "{v}");

    // The recorded orphan moves down a line: still baselined.
    fs::write(root.join("src.ts"), "\n// @spec AUTH-404\n").unwrap();
    let (code, v) = check_with(root, &["--baseline", b]);
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(v["findings"].as_array().unwrap().len(), 0, "{v}");
    assert_eq!(
        (&v["baseline"]["baselined"], &v["baseline"]["resolved"]),
        (&serde_json::json!(1), &serde_json::json!(0)),
        "{v}"
    );

    // A new orphan fails the gate on its own.
    fs::write(root.join("other.ts"), "// @spec AUTH-405\n").unwrap();
    let (code, v) = check_with(root, &["--baseline", b]);
    assert_eq!(code, Some(1), "{v}");
    let specs: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["spec"].as_str())
        .collect();
    assert_eq!(specs, ["AUTH-405"], "{v}");

    // Fixing the recorded one shows the baseline can shrink.
    fs::remove_file(root.join("src.ts")).unwrap();
    fs::remove_file(root.join("other.ts")).unwrap();
    let (code, v) = check_with(root, &["--baseline", b]);
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(v["baseline"]["resolved"], 1, "{v}");
}

/// The `(line, id)` of each finding in a `--json` report.
fn lines_and_ids(v: &serde_json::Value) -> Vec<(u64, String)> {
    v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["location"]["line"].as_u64().unwrap(),
                f["id"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

// @spec CLI-019
#[test]
fn a_baselined_copy_keeps_its_id() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_minimal_repo(root, "");
    fs::write(root.join("src.ts"), "// @spec AUTH-099\n").unwrap();
    let baseline = root.join("lid-baseline.json");
    let b = baseline.to_str().unwrap();
    let (code, v) = check_with(root, &["--write-baseline", b]);
    assert_eq!(code, Some(0), "{v}");
    fs::write(
        root.join("src.ts"),
        "// @spec AUTH-099\n\n\n// @spec AUTH-099\n",
    )
    .unwrap();

    let (_, without) = check_with(root, &["--no-baseline"]);
    let (_, with) = check_with(root, &["--baseline", b]);

    let all = lines_and_ids(&without);
    let lines: Vec<u64> = all.iter().map(|(line, _)| *line).collect();
    assert_eq!(lines, [1, 4], "{without}");
    let second = format!("{}-2", all[0].1);
    assert_eq!(all[1].1, second, "{without}");
    assert_eq!(with["baseline"]["baselined"], 1, "{with}");
    assert_eq!(lines_and_ids(&with), [(4, second)], "{with}");
}

#[test]
fn an_unreadable_baseline_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");
    let bad = dir.path().join("lid-baseline.json");
    fs::write(&bad, "{\"version\": 9, \"findings\": []}").unwrap();

    let (code, v) = check_with(dir.path(), &["--baseline", bad.to_str().unwrap()]);

    assert_eq!(code, Some(2), "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("version 9"),
        "{v}"
    );
    let missing = dir.path().join("nope.json");
    let (code, _) = check_with(dir.path(), &["--baseline", missing.to_str().unwrap()]);
    assert_eq!(code, Some(2));
}

/// A reverse orphan (`AUTH-404`) and a coverage finding (`AUTH-001` has no
/// test citation).
fn repo_with_two_checks_failing(root: &Path) {
    make_minimal_repo(root, "");
    fs::remove_file(root.join("tests/auth.test.ts")).unwrap();
    fs::write(root.join("src.ts"), "// @spec AUTH-404\n").unwrap();
}

#[test]
fn checks_left_out_by_only_are_not_reported_as_resolved() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    repo_with_two_checks_failing(root);
    let baseline = root.join("lid-baseline.json");
    let b = baseline.to_str().unwrap();
    let (_, v) = check_with(root, &["--write-baseline", b]);
    assert_eq!(v["baseline"]["findings"], 2, "{v}");

    let (code, v) = check_with(root, &["--only", "reverse-orphan", "--baseline", b]);

    assert_eq!(code, Some(0), "{v}");
    assert_eq!(
        (&v["baseline"]["baselined"], &v["baseline"]["resolved"]),
        (&serde_json::json!(1), &serde_json::json!(0)),
        "{v}"
    );
}

#[test]
fn write_baseline_records_only_the_checks_only_selects() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    repo_with_two_checks_failing(root);
    let baseline = root.join("lid-baseline.json");
    let b = baseline.to_str().unwrap();

    let (code, v) = check_with(root, &["--only", "reverse-orphan", "--write-baseline", b]);

    assert_eq!(code, Some(0), "{v}");
    assert_eq!(v["baseline"]["findings"], 1, "{v}");
    let file: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&baseline).unwrap()).unwrap();
    let checks: Vec<&str> = file["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["check"].as_str().unwrap())
        .collect();
    assert_eq!(checks, ["reverse-orphan"], "{file}");
}

fn have_git() -> bool {
    std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Run git in `dir`, isolated from the developer's git config.
fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        // Ignore a repository named by the environment (git sets GIT_DIR in hooks and `rebase --exec`).
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_COMMON_DIR")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=lid",
            "-c",
            "user.email=lid@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        // A config file that does not exist reads as empty on every OS.
        .env(
            "GIT_CONFIG_GLOBAL",
            std::env::temp_dir().join("lid-tooling-tests-no-gitconfig"),
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A git repository holding a LID project in `proj/` with three
/// implemented, test-cited specs, committed once.
fn committed_project(dir: &Path) -> std::path::PathBuf {
    let root = dir.join("proj");
    make_minimal_repo(&root, "");
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n- [x] **AUTH-002**: ok.\n- [x] **AUTH-003**: ok.\n",
    )
    .unwrap();
    fs::write(
        root.join("tests/auth.test.ts"),
        "// @spec AUTH-001, AUTH-002, AUTH-003\n",
    )
    .unwrap();
    git(dir, &["init", "-q"]);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "base"]);
    root
}

// @spec CLI-022, CORE-026
#[test]
fn base_reports_specs_downgraded_or_deleted_with_their_last_citation() {
    if !have_git() {
        eprintln!("git is not on PATH; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = committed_project(dir.path());
    // AUTH-002 flips to [ ], AUTH-003 is deleted, and both lose their citation.
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n- [ ] **AUTH-002**: ok.\n",
    )
    .unwrap();
    fs::write(root.join("tests/auth.test.ts"), "// @spec AUTH-001\n").unwrap();
    git(dir.path(), &["commit", "-q", "-am", "drop links"]);

    // Without --base, every check accepts the change.
    let (code, v) = check_with(&root, &[]);
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(v["findings"].as_array().unwrap().len(), 0, "{v}");

    let status_before = std::process::Command::new("git")
        // Ignore a repository named by the environment (git sets GIT_DIR in hooks and `rebase --exec`).
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_COMMON_DIR")
        .arg("-C")
        .arg(dir.path())
        .args(["status", "--porcelain"])
        .output()
        .unwrap()
        .stdout;
    let (code, v) = check_with(&root, &["--base", "HEAD~1"]);
    assert_eq!(code, Some(0), "warnings do not fail the default gate: {v}");
    let got: Vec<(&str, &str, Option<u64>)> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            assert_eq!(f["check"], "lost-links", "{v}");
            assert_eq!(f["severity"], "warning", "{v}");
            (
                f["spec"].as_str().unwrap(),
                f["message"].as_str().unwrap(),
                f["location"]["line"].as_u64(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                "AUTH-002",
                "spec `AUTH-002` was implemented and cited at HEAD~1; it is now [ ] and nothing cites it",
                Some(4)
            ),
            (
                "AUTH-003",
                "spec `AUTH-003` was implemented and cited at HEAD~1; it was deleted together with its last citation",
                None
            ),
        ],
        "{v}"
    );
    let (code, _) = check_with(&root, &["--base", "HEAD~1", "--fail-on", "warning"]);
    assert_eq!(code, Some(1));

    // The repository, index and worktree are untouched.
    let status_after = std::process::Command::new("git")
        // Ignore a repository named by the environment (git sets GIT_DIR in hooks and `rebase --exec`).
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_COMMON_DIR")
        .arg("-C")
        .arg(dir.path())
        .args(["status", "--porcelain"])
        .output()
        .unwrap()
        .stdout;
    assert_eq!(status_before, status_after);
}

// @spec CORE-026
#[test]
fn base_reads_the_project_as_discovery_would_at_that_revision() {
    if !have_git() {
        eprintln!("git is not on PATH; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("proj");
    make_minimal_repo(&root, "");
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n- [x] **AUTH-002**: ok.\n- [x] **AUTH-003**: ok.\n",
    )
    .unwrap();
    // At the base, AUTH-002 is cited only from a hidden directory and AUTH-003
    // only from a path `.ignore` excludes: discovery sees neither citation.
    fs::create_dir_all(root.join(".cache")).unwrap();
    fs::write(root.join(".cache/x.ts"), "// @spec AUTH-002\n").unwrap();
    fs::create_dir_all(root.join("vendor")).unwrap();
    fs::write(root.join("vendor/t.ts"), "// @spec AUTH-003\n").unwrap();
    fs::write(root.join(".ignore"), "vendor/\n").unwrap();
    git(dir.path(), &["init", "-q"]);
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "base"]);
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n",
    )
    .unwrap();
    git(dir.path(), &["commit", "-q", "-am", "drop two specs"]);

    let (_, v) = check_with(&root, &["--only", "lost-links", "--base", "HEAD~1"]);

    assert_eq!(v["findings"], serde_json::json!([]), "{v}");
}

// @spec CORE-026
#[test]
fn base_honours_gitignore_as_head_discovery_does() {
    if !have_git() {
        eprintln!("git is not on PATH; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("proj");
    make_minimal_repo(&root, "");
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n- [x] **AUTH-002**: ok.\n- [x] **AUTH-003**: ok.\n",
    )
    .unwrap();
    // At the base, AUTH-002 is cited only from a path the project's
    // `.gitignore` excludes, AUTH-003 only from one the repository top's
    // `.gitignore` excludes. Both were committed with `add -f`.
    fs::create_dir_all(root.join("vendor")).unwrap();
    fs::write(root.join("vendor/t.ts"), "// @spec AUTH-002\n").unwrap();
    fs::write(root.join(".gitignore"), "vendor/\n").unwrap();
    fs::create_dir_all(root.join("third")).unwrap();
    fs::write(root.join("third/t.ts"), "// @spec AUTH-003\n").unwrap();
    fs::write(dir.path().join(".gitignore"), "/proj/third/\n").unwrap();
    git(dir.path(), &["init", "-q"]);
    git(dir.path(), &["add", "-A", "-f"]);
    git(dir.path(), &["commit", "-q", "-m", "base"]);
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n",
    )
    .unwrap();
    git(dir.path(), &["commit", "-q", "-am", "drop two specs"]);

    let (_, v) = check_with(&root, &["--only", "lost-links", "--base", "HEAD~1"]);

    assert_eq!(v["findings"], serde_json::json!([]), "{v}");
}

// @spec CORE-026
#[test]
fn base_finds_a_project_under_a_hidden_directory_of_the_repo() {
    if !have_git() {
        eprintln!("git is not on PATH; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join(".foo/proj");
    make_minimal_repo(&root, "");
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n- [x] **AUTH-002**: ok.\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("tests")).unwrap();
    fs::write(root.join("tests/two.test.ts"), "// @spec AUTH-002\n").unwrap();
    git(dir.path(), &["init", "-q"]);
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "base"]);
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n",
    )
    .unwrap();
    fs::remove_file(root.join("tests/two.test.ts")).unwrap();
    git(dir.path(), &["commit", "-q", "-am", "drop AUTH-002"]);

    let (code, v) = check_with(&root, &["--only", "lost-links", "--base", "HEAD~1"]);

    assert_eq!(code, Some(0), "lost links are warnings: {v}");
    let specs: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["spec"].as_str())
        .collect();
    assert_eq!(specs, ["AUTH-002"], "{v}");
}

// @spec CLI-023
#[test]
fn base_with_an_unknown_revision_exits_2() {
    if !have_git() {
        eprintln!("git is not on PATH; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = committed_project(dir.path());
    let (code, v) = check_with(&root, &["--base", "no-such-branch"]);
    assert_eq!(code, Some(2), "{v}");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("unknown revision `no-such-branch`"), "{v}");
}

#[test]
fn base_without_the_project_exits_2() {
    if !have_git() {
        eprintln!("git is not on PATH; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("README.md"), "# not yet\n").unwrap();
    git(dir.path(), &["init", "-q"]);
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "before lid"]);
    let root = dir.path().join("proj");
    make_minimal_repo(&root, "");
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "add lid"]);

    let (code, v) = check_with(&root, &["--base", "HEAD~1"]);
    assert_eq!(code, Some(2), "{v}");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("no LID project"), "{v}");
}

#[test]
fn base_keeps_export_ignored_tests() {
    if !have_git() {
        eprintln!("git is not on PATH; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = committed_project(dir.path());
    fs::write(
        dir.path().join(".gitattributes"),
        "/proj/tests export-ignore\n",
    )
    .unwrap();
    git(dir.path(), &["add", "-A"]);
    git(
        dir.path(),
        &["commit", "-q", "-m", "keep tests out of archives"],
    );
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n- [ ] **AUTH-002**: ok.\n- [x] **AUTH-003**: ok.\n",
    )
    .unwrap();
    fs::write(
        root.join("tests/auth.test.ts"),
        "// @spec AUTH-001, AUTH-003\n",
    )
    .unwrap();

    let (_, v) = check_with(&root, &["--only", "lost-links", "--base", "HEAD"]);

    let specs: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["spec"].as_str().unwrap())
        .collect();
    assert_eq!(specs, ["AUTH-002"], "{v}");
}

// @spec CLI-022, CORE-026
#[test]
fn base_ignores_a_repository_named_by_git_dir() {
    if !have_git() {
        eprintln!("git is not on PATH; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = committed_project(dir.path());
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n- [ ] **AUTH-002**: ok.\n",
    )
    .unwrap();
    fs::write(root.join("tests/auth.test.ts"), "// @spec AUTH-001\n").unwrap();
    git(dir.path(), &["commit", "-q", "-am", "drop links"]);
    // A hook's repository with one commit, so HEAD~1 does not exist there.
    let decoy = tempfile::tempdir().unwrap();
    git(decoy.path(), &["init", "-q"]);
    git(
        decoy.path(),
        &["commit", "-q", "--allow-empty", "-m", "decoy"],
    );

    let out = Command::cargo_bin("lidc")
        .unwrap()
        .env("GIT_DIR", decoy.path().join(".git"))
        .env("GIT_WORK_TREE", decoy.path())
        .arg("--root")
        .arg(&root)
        .args(["--json", "check", "--base", "HEAD~1"])
        .output()
        .unwrap();

    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let specs: Vec<&str> = v["findings"]
        .as_array()
        .expect("lidc printed findings")
        .iter()
        .filter(|f| f["check"] == "lost-links")
        .map(|f| f["spec"].as_str().unwrap())
        .collect();
    assert_eq!(specs, ["AUTH-002", "AUTH-003"], "{v}");
}

/// A project with three implemented specs, each cited from its own test
/// file, and a JUnit report under `reports/` in which AUTH-001's test
/// passes, AUTH-002's fails and AUTH-003's has no result.
fn project_with_results(root: &Path) {
    make_minimal_repo(root, "");
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n- [x] **AUTH-002**: ok.\n- [x] **AUTH-003**: ok.\n",
    )
    .unwrap();
    fs::write(root.join("tests/auth.test.ts"), "// @spec AUTH-001\n").unwrap();
    fs::write(root.join("tests/session.test.ts"), "// @spec AUTH-002\n").unwrap();
    fs::write(root.join("tests/expiry.test.ts"), "// @spec AUTH-003\n").unwrap();
    fs::create_dir_all(root.join("reports/unit")).unwrap();
    fs::write(
        root.join("reports/unit/junit.xml"),
        r#"<?xml version="1.0"?>
<testsuites><testsuite name="unit">
  <testcase name="logs in" classname="auth" file="./tests/auth.test.ts"/>
  <testcase name="keeps &quot;session&quot;" file="tests/session.test.ts"><failure message="expected 1"/></testcase>
</testsuite></testsuites>
"#,
    )
    .unwrap();
}

// @spec CLI-024, CORE-027, CORE-028
#[test]
fn results_prove_pass_and_report_failing_and_unrun_tests() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project_with_results(root);

    // Without --results, coverage accepts all three.
    let (code, v) = check_with(root, &[]);
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(v["findings"].as_array().unwrap().len(), 0, "{v}");

    // The glob is read from the working directory.
    let out = Command::cargo_bin("lidc")
        .unwrap()
        .current_dir(root)
        .args(["--json", "check", "--results", "reports/**/*.xml"])
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "a failing test is an error: {v}"
    );
    let got: Vec<(&str, &str, &str, u64)> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            assert_eq!(f["check"], "proven-coverage", "{v}");
            (
                f["spec"].as_str().unwrap(),
                f["severity"].as_str().unwrap(),
                f["message"].as_str().unwrap(),
                f["location"]["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                "AUTH-002",
                "error",
                "spec `AUTH-002`: a test in tests/session.test.ts fails (keeps \"session\"; matched by file)",
                4
            ),
            (
                "AUTH-003",
                "warning",
                "spec `AUTH-003`: no test result covers its test citations in tests/expiry.test.ts (no result names these files)",
                5
            ),
        ],
        "{v}"
    );
}

// @spec CLI-024, CORE-028
#[test]
fn results_join_by_classname_and_report_under_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project_with_results(root);
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n- [x] **AUTH-002**: ok.\n- [x] **AUTH-003**: ok.\n- [x] **AUTH-004**: ok.\n",
    )
    .unwrap();
    fs::write(root.join("tests/auth.rs"), "// @spec AUTH-004\n").unwrap();
    // Surefire-style: no `file`, only a classname naming the test file.
    fs::write(
        root.join("reports/unit/surefire.xml"),
        r#"<testsuite name="tests.auth"><testcase name="rejects" classname="tests.auth"><failure/></testcase></testsuite>"#,
    )
    .unwrap();

    let pattern = format!("{}/reports/**/*.xml", root.display());
    // --only picks the regular checks; proven-coverage still reports.
    let (code, v) = check_with(root, &["--only", "coverage", "--results", &pattern]);
    assert_eq!(code, Some(1), "{v}");
    let got: Vec<(&str, &str)> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            assert_eq!(f["check"], "proven-coverage", "{v}");
            (f["spec"].as_str().unwrap(), f["severity"].as_str().unwrap())
        })
        .collect();
    assert_eq!(
        got,
        [
            ("AUTH-002", "error"),
            ("AUTH-003", "warning"),
            ("AUTH-004", "error"),
        ],
        "{v}"
    );
}

// @spec CLI-025
#[test]
fn results_matching_nothing_or_not_junit_exit_2() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project_with_results(root);
    fs::write(root.join("reports/notes.txt"), "not a report\n").unwrap();

    let pattern = format!("{}/reports/*.json", root.display());
    let (code, v) = check_with(root, &["--results", &pattern]);
    assert_eq!(code, Some(2), "{v}");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("no file matches"), "{v}");

    let file = root.join("reports/notes.txt");
    let (code, v) = check_with(root, &["--results", file.to_str().unwrap()]);
    assert_eq!(code, Some(2), "{v}");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("not a JUnit XML report"), "{v}");
}

#[test]
fn a_non_lid_index_is_explained_once_in_the_error() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("docs/arrows")).unwrap();
    fs::write(
        dir.path().join("docs/arrows/index.yaml"),
        "schema_version: 2\narrows:\n  - id: auth\n",
    )
    .unwrap();

    let out = Command::cargo_bin("lidc")
        .unwrap()
        .arg("--root")
        .arg(dir.path())
        .args(["--json", "check"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let msg = v["error"]["message"].as_str().unwrap();
    assert!(msg.contains("must be a map keyed by segment ID"), "{msg}");
    assert_eq!(msg.matches("expected a map").count(), 1, "{msg}");

    let out = Command::cargo_bin("lidc")
        .unwrap()
        .arg("--root")
        .arg(dir.path())
        .arg("check")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains("must be a map keyed by segment ID"),
        "{stderr}"
    );
    assert_eq!(stderr.matches("expected a map").count(), 1, "{stderr}");
}

fn add_settings(root: &Path, yaml: &str) {
    let index = root.join("docs/arrows/index.yaml");
    let text = fs::read_to_string(&index).unwrap() + yaml;
    fs::write(index, text).unwrap();
}

fn checks_and_specs(v: &serde_json::Value) -> Vec<(String, String)> {
    v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["check"].as_str().unwrap().to_owned(),
                f["spec"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

// @spec CLI-028, CLI-030
#[test]
fn settings_results_are_read_from_the_root_unless_overridden() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project_with_results(root);
    add_settings(root, "settings:\n  results: [reports/**/*.xml]\n");

    // Read from the project root, whatever the working directory.
    let (code, v) = check_with(root, &[]);
    assert_eq!(code, Some(1), "{v}");
    let proven = [
        ("proven-coverage".to_owned(), "AUTH-002".to_owned()),
        ("proven-coverage".to_owned(), "AUTH-003".to_owned()),
    ];
    assert_eq!(checks_and_specs(&v), proven, "{v}");

    for off in [&["--no-results"][..], &["--only", "coverage"][..]] {
        let (code, v) = check_with(root, off);
        assert_eq!(
            (code, checks_and_specs(&v)),
            (Some(0), vec![]),
            "{off:?}: {v}"
        );
    }

    // An explicit --results wins: here every test passes.
    fs::write(
        root.join("all-pass.xml"),
        r#"<testsuite name="u">
  <testcase name="a" file="tests/auth.test.ts"/>
  <testcase name="b" file="tests/session.test.ts"/>
  <testcase name="c" file="tests/expiry.test.ts"/>
</testsuite>
"#,
    )
    .unwrap();
    let explicit = root.join("all-pass.xml");
    let (code, v) = check_with(root, &["--results", explicit.to_str().unwrap()]);
    assert_eq!((code, checks_and_specs(&v)), (Some(0), vec![]), "{v}");

    // A settings pattern that matches nothing is an error, as a flag's is.
    fs::write(
        root.join("docs/arrows/index.yaml"),
        fs::read_to_string(root.join("docs/arrows/index.yaml"))
            .unwrap()
            .replace("reports/**/*.xml", "missing/*.xml"),
    )
    .unwrap();
    let (code, v) = check_with(root, &[]);
    assert_eq!(code, Some(2), "{v}");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("settings.results"), "{v}");
    assert!(message.contains("no file matches"), "{v}");
}

#[test]
fn baselined_findings_of_settings_results_count_as_resolved_once_gone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project_with_results(root);
    add_settings(root, "settings:\n  results: [reports/**/*.xml]\n");
    let baseline = root.join("lid-baseline.json");
    let b = baseline.to_str().unwrap();
    let (_, v) = check_with(root, &["--write-baseline", b]);
    assert_eq!(v["baseline"]["findings"], 2, "{v}");
    fs::write(
        root.join("reports/unit/junit.xml"),
        r#"<testsuite name="u">
  <testcase name="a" file="tests/auth.test.ts"/>
  <testcase name="b" file="tests/session.test.ts"/>
  <testcase name="c" file="tests/expiry.test.ts"/>
</testsuite>
"#,
    )
    .unwrap();

    // settings.results ran proven-coverage, so its two entries are resolved.
    let (code, v) = check_with(root, &["--baseline", b]);
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(v["baseline"]["resolved"], 2, "{v}");

    // With --no-results it did not run: nothing of it is resolved.
    let (code, v) = check_with(root, &["--no-results", "--baseline", b]);
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(v["baseline"]["resolved"], 0, "{v}");
}

// @spec CLI-029, CLI-030
#[test]
fn settings_base_is_compared_with_unless_overridden() {
    if !have_git() {
        eprintln!("git is not on PATH; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = committed_project(dir.path());
    git(dir.path(), &["tag", "before"]);
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n- [ ] **AUTH-002**: ok.\n- [x] **AUTH-003**: ok.\n",
    )
    .unwrap();
    fs::write(
        root.join("tests/auth.test.ts"),
        "// @spec AUTH-001, AUTH-003\n",
    )
    .unwrap();
    add_settings(&root, "settings:\n  base: before\n");
    git(dir.path(), &["commit", "-q", "-am", "drop AUTH-002"]);

    let lost = vec![("lost-links".to_owned(), "AUTH-002".to_owned())];
    let (code, v) = check_with(&root, &[]);
    assert_eq!((code, checks_and_specs(&v)), (Some(0), lost), "{v}");
    for off in [
        &["--no-base"][..],
        &["--only", "coverage"][..],
        &["--base", "HEAD"][..],
    ] {
        let (code, v) = check_with(&root, off);
        assert_eq!(
            (code, checks_and_specs(&v)),
            (Some(0), vec![]),
            "{off:?}: {v}"
        );
    }

    fs::write(
        root.join("docs/arrows/index.yaml"),
        fs::read_to_string(root.join("docs/arrows/index.yaml"))
            .unwrap()
            .replace("base: before", "base: no-such-branch"),
    )
    .unwrap();
    let (code, v) = check_with(&root, &[]);
    assert_eq!(code, Some(2), "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("settings.base no-such-branch"),
        "{v}"
    );
}

#[test]
fn no_results_and_no_base_conflict_with_their_flags() {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");
    for args in [
        &["--no-results", "--results", "r.xml"][..],
        &["--no-base", "--base", "main"][..],
    ] {
        let out = Command::cargo_bin("lidc")
            .unwrap()
            .arg("--root")
            .arg(dir.path())
            .arg("check")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn naming_an_evidence_check_without_its_input_warns() {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "");
    let stderr = |args: &[&str]| {
        let out = Command::cargo_bin("lidc")
            .unwrap()
            .arg("--root")
            .arg(dir.path())
            .arg("check")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        String::from_utf8(out.stderr).unwrap()
    };
    let results = "warning: proven-coverage reports nothing without --results or settings.results";
    let base = "warning: lost-links reports nothing without --base or settings.base";
    let both = stderr(&["--only", "proven-coverage,lost-links,coverage"]);
    assert!(both.contains(results) && both.contains(base), "{both}");
    // Not named, or named with its input: no warning.
    assert_eq!(stderr(&[]), "");
    assert_eq!(stderr(&["--only", "coverage"]), "");
    fs::write(
        dir.path().join("r.xml"),
        "<testsuite><testcase name=\"t\" file=\"tests/x.rs\"/></testsuite>\n",
    )
    .unwrap();
    let r = dir.path().join("r.xml");
    assert_eq!(
        stderr(&[
            "--only",
            "proven-coverage",
            "--results",
            r.to_str().unwrap()
        ]),
        ""
    );
    // settings.checks names it too.
    let index = dir.path().join("docs/arrows/index.yaml");
    let text = fs::read_to_string(&index).unwrap();
    fs::write(
        &index,
        format!("{text}settings:\n  checks: [coverage, proven-coverage]\n"),
    )
    .unwrap();
    assert!(stderr(&[]).contains(results));
}

// @spec CLI-028
#[cfg(unix)]
#[test]
fn settings_results_are_not_read_through_a_symlink_out_of_the_project() {
    let outside = tempfile::tempdir().unwrap();
    fs::write(
        outside.path().join("junit.xml"),
        "<testsuite><testcase name=\"a\" file=\"tests/auth.test.ts\"/></testsuite>\n",
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_minimal_repo(root, "settings:\n  results: [reports/*.xml]\n");
    std::os::unix::fs::symlink(outside.path(), root.join("reports")).unwrap();
    let (code, v) = check_with(root, &[]);
    assert_eq!(code, Some(2), "{v}");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("leads outside the project"), "{v}");
}

// @spec CORE-034
#[test]
fn results_are_joined_to_the_test_under_each_citation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_minimal_repo(root, "");
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n- [x] **AUTH-002**: ok.\n- [x] **AUTH-003**: ok.\n- [x] **AUTH-004**: ok.\n- [x] **AUTH-005**: ok.\n",
    )
    .unwrap();
    fs::write(
        root.join("tests/auth.test.ts"),
        "// @spec AUTH-001\nit(\"logs in\", () => {\n  expect(1).toBe(1);\n});\n\n// @spec AUTH-002\nit(\"logs out\", () => {\n  expect(1).toBe(2);\n});\n",
    )
    .unwrap();
    fs::write(
        root.join("tests/test_counts.py"),
        "# @spec AUTH-003\n@pytest.mark.parametrize(\"n\", [1, 2])\ndef test_counts(n):\n    assert n < 2\n\n# @spec AUTH-004\ndef test_other():\n    assert True\n",
    )
    .unwrap();
    fs::write(
        root.join("tests/misc.test.ts"),
        "// @spec AUTH-005\nit(\"is named here\", () => {});\n",
    )
    .unwrap();
    fs::write(
        root.join("junit.xml"),
        r#"<testsuites>
  <testsuite name="ts">
    <testcase name="auth logs in" file="tests/auth.test.ts"/>
    <testcase name="auth logs out" file="tests/auth.test.ts"><failure/></testcase>
    <testcase name="renamed since" file="tests/misc.test.ts"><failure/></testcase>
  </testsuite>
  <testsuite name="py">
    <testcase name="test_counts[1]" classname="tests.test_counts"/>
    <testcase name="test_counts[2]" classname="tests.test_counts"><failure/></testcase>
    <testcase name="test_other" classname="tests.test_counts"/>
  </testsuite>
</testsuites>
"#,
    )
    .unwrap();
    let results = root.join("junit.xml");
    let (code, v) = check_with(
        root,
        &["--only", "coverage", "--results", results.to_str().unwrap()],
    );
    assert_eq!(code, Some(1), "{v}");
    let got: Vec<(&str, &str, &str)> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["spec"].as_str().unwrap(),
                f["severity"].as_str().unwrap(),
                f["message"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                "AUTH-002",
                "error",
                "spec `AUTH-002`: a test in tests/auth.test.ts fails (auth logs out)"
            ),
            (
                "AUTH-003",
                "error",
                "spec `AUTH-003`: a test in tests/test_counts.py fails (test_counts[2])"
            ),
            (
                "AUTH-005",
                "error",
                "spec `AUTH-005`: a test in tests/misc.test.ts fails (renamed since; matched by file)"
            ),
        ],
        "{v}"
    );
}

// @spec CORE-034
#[test]
fn results_join_groups_stacked_citations_and_sibling_titles() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_minimal_repo(root, "");
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n- [x] **AUTH-002**: ok.\n- [x] **AUTH-003**: ok.\n- [x] **AUTH-004**: ok.\n- [x] **AUTH-005**: ok.\n",
    )
    .unwrap();
    fs::write(
        root.join("tests/auth.test.ts"),
        "// @spec AUTH-001\ndescribe(\"auth\", () => {\n  it(\"a\", () => {});\n  it(\"b\", () => {});\n});\n\n// @spec AUTH-002\n// @spec AUTH-003\nit(\"logs in\", () => {});\n\nit(\"user logs in\", () => {});\n\n// @spec AUTH-004\nit(\"later\", () => {});\n",
    )
    .unwrap();
    // AUTH-005's own file passes.
    fs::write(
        root.join("tests/other.test.ts"),
        "// @spec AUTH-005\nit(\"x\", () => {});\n",
    )
    .unwrap();
    fs::write(
        root.join("junit.xml"),
        r#"<testsuite name="ts">
  <testcase name="auth a" file="tests/auth.test.ts"/>
  <testcase name="auth b" file="tests/auth.test.ts"><failure/></testcase>
  <testcase name="logs in" file="tests/auth.test.ts"/>
  <testcase name="user logs in" file="tests/auth.test.ts"><failure/></testcase>
  <testcase name="later" file="tests/auth.test.ts"><skipped/></testcase>
  <testcase name="x" file="tests/other.test.ts"/>
</testsuite>
"#,
    )
    .unwrap();
    let results = root.join("junit.xml");
    let (code, v) = check_with(
        root,
        &["--only", "coverage", "--results", results.to_str().unwrap()],
    );
    assert_eq!(code, Some(1), "{v}");
    let got: Vec<(&str, &str, &str)> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["spec"].as_str().unwrap(),
                f["severity"].as_str().unwrap(),
                f["message"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            // A group's citation counts every case of the file.
            (
                "AUTH-001",
                "error",
                "spec `AUTH-001`: a test in tests/auth.test.ts fails (auth b; matched by file)"
            ),
            // AUTH-002 and AUTH-003 share `logs in`, which passes; the failing
            // `user logs in` is another test. `later` was skipped.
            (
                "AUTH-004",
                "warning",
                "spec `AUTH-004`: no test result covers its test citations in tests/auth.test.ts (every matching test was skipped)"
            ),
        ],
        "{v}"
    );
}

/// The proven-coverage findings for AUTH-001 and AUTH-002 given one test
/// file and its JUnit run, as (spec, severity).
fn proven_findings(test_file: &str, body: &str, junit: &str) -> Vec<(String, String)> {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_minimal_repo(root, "");
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "# auth\n\n- [x] **AUTH-001**: ok.\n- [x] **AUTH-002**: ok.\n",
    )
    .unwrap();
    fs::write(root.join(test_file), body).unwrap();
    fs::write(root.join("junit.xml"), junit).unwrap();
    let results = root.join("junit.xml");
    let (_code, v) = check_with(
        root,
        &["--only", "coverage", "--results", results.to_str().unwrap()],
    );
    v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["check"] == "proven-coverage")
        .map(|f| {
            (
                f["spec"].as_str().unwrap().to_owned(),
                f["severity"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[test]
fn results_report_a_cited_test_failing_beside_a_passing_namesake_in_another_group() {
    let got = proven_findings(
        "tests/a.test.ts",
        "describe(\"user\", () => {\n  it(\"saves\", () => {});\n});\ndescribe(\"admin\", () => {\n  // @spec AUTH-002\n  it(\"saves\", () => {});\n});\n",
        r#"<testsuite name="ts">
  <testcase name="user saves" file="tests/a.test.ts"/>
  <testcase name="admin saves" file="tests/a.test.ts"><failure/></testcase>
</testsuite>
"#,
    );
    assert!(
        got.contains(&("AUTH-002".into(), "error".into())),
        "{got:?}"
    );
    let got = proven_findings(
        "tests/m.rs",
        "mod a {\n    #[test]\n    fn works() {}\n}\nmod bb {\n    // @spec AUTH-002\n    #[test]\n    fn works() {}\n}\n",
        r#"<testsuite name="rs">
  <testcase name="a::works" file="tests/m.rs"/>
  <testcase name="bb::works" file="tests/m.rs"><failure/></testcase>
</testsuite>
"#,
    );
    assert!(
        got.contains(&("AUTH-002".into(), "error".into())),
        "{got:?}"
    );
}

#[test]
fn results_join_trailing_citations_on_consecutive_one_line_tests_to_their_own_test() {
    let got = proven_findings(
        "tests/t.test.ts",
        "it(\"a\", () => expect(1).toBe(2)); // @spec AUTH-001\nit(\"b\", () => expect(1).toBe(1)); // @spec AUTH-002\n",
        r#"<testsuite name="ts">
  <testcase name="a" file="tests/t.test.ts"><failure/></testcase>
  <testcase name="b" file="tests/t.test.ts"/>
</testsuite>
"#,
    );
    assert_eq!(got, [("AUTH-001".to_owned(), "error".to_owned())]);
}

#[test]
fn settings_fail_on_sets_the_default_gate() {
    let dir = tempfile::tempdir().unwrap();
    make_minimal_repo(dir.path(), "settings:\n  fail_on: warning\n");
    // A design doc no arrow references: an `orphan` warning, nothing worse.
    fs::create_dir_all(dir.path().join("docs/intent/lonely")).unwrap();
    fs::write(
        dir.path().join("docs/intent/lonely/lonely-design.md"),
        "# Design: lonely\n\n## Decisions & Alternatives\n\n| Decision | Chosen | Alternatives | Rationale |\n| --- | --- | --- | --- |\n| Foo | Bar | Baz | Qux |\n",
    )
    .unwrap();

    let (code, v) = check_with(dir.path(), &[]);
    assert_eq!(code, Some(1), "settings.fail_on was not the default: {v}");
    let (code, v) = check_with(dir.path(), &["--fail-on", "error"]);
    assert_eq!(code, Some(0), "--fail-on did not win over settings: {v}");
}

#[test]
fn no_baseline_ignores_the_settings_baseline() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_minimal_repo(root, "settings:\n  baseline: lid-baseline.json\n");
    fs::write(root.join("src.ts"), "// @spec AUTH-404\n").unwrap();
    let baseline = root.join("lid-baseline.json");
    let (code, v) = check_with(root, &["--write-baseline", baseline.to_str().unwrap()]);
    assert_eq!(
        (code, &v["baseline"]["findings"]),
        (Some(0), &serde_json::json!(1)),
        "{v}"
    );

    let (code, v) = check_with(root, &[]);
    assert_eq!(code, Some(0), "settings.baseline was not applied: {v}");
    let (code, v) = check_with(root, &["--no-baseline"]);
    assert_eq!(
        code,
        Some(1),
        "--no-baseline still applied settings.baseline: {v}"
    );
}

/// A project whose settings.baseline records an orphan that has since been
/// fixed, so the baseline can shrink.
fn repo_with_a_shrinkable_settings_baseline(root: &Path) {
    make_minimal_repo(root, "settings:\n  baseline: lid-baseline.json\n");
    fs::write(root.join("src.ts"), "// @spec AUTH-404\n").unwrap();
    let baseline = root.join("lid-baseline.json");
    let (code, v) = check_with(root, &["--write-baseline", baseline.to_str().unwrap()]);
    assert_eq!(code, Some(0), "{v}");
    fs::remove_file(root.join("src.ts")).unwrap();
}

#[test]
fn the_shrink_hint_names_the_settings_baseline_from_any_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    repo_with_a_shrinkable_settings_baseline(root);
    let elsewhere = tempfile::tempdir().unwrap();

    let out = Command::cargo_bin("lidc")
        .unwrap()
        .current_dir(elsewhere.path())
        .arg("--root")
        .arg(root)
        .arg("check")
        .output()
        .unwrap();

    let text = String::from_utf8_lossy(&out.stdout);
    let hint = text
        .lines()
        .find_map(|l| l.strip_prefix("run `lidc check --write-baseline "))
        .and_then(|rest| rest.strip_suffix("` to shrink it"))
        .expect("a shrink hint");
    let named = elsewhere.path().join(hint);
    assert_eq!(
        fs::canonicalize(&named).ok(),
        Some(fs::canonicalize(root.join("lid-baseline.json")).unwrap()),
        "hint {hint:?} does not name the baseline from {:?}",
        elsewhere.path()
    );
}

#[test]
fn the_json_report_gives_the_settings_baseline_as_written() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    repo_with_a_shrinkable_settings_baseline(root);

    let (code, v) = check_with(root, &[]);

    assert_eq!(code, Some(0), "{v}");
    assert_eq!(v["baseline"]["path"], "lid-baseline.json", "{v}");
    assert_eq!(v["baseline"]["resolved"], 1, "{v}");
}
