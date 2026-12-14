//! Example tests of the machine-facing contract in
//! `docs/intent/{mcp,cli,core}/*-specs.md`, driven through the real binaries.
//!
//! A test marked `#[ignore = "gap …"]` fails at HEAD; it is the
//! reproduction for that ledger entry, and the fix must make it pass.
//! Run them with `cargo test -p lid-conformance -- --ignored`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::Path;

use lid_conformance::generate::{
    Decisions, Declared, Form, GenProject, GenSeg, GenSpec, Status, write, write_project,
};
use lid_conformance::surfaces::{cli, mcp::Mcp};
use serde_json::{Value, json};

/// Segments whose names are prefixes of one another, two specs each.
/// Pool indices: 1 task, 2 task-tracker, 3 prior-src, 4 prior-srch.
fn adversarial(dir: &Path) {
    let seg = |pool: usize| GenSeg {
        pool,
        declared: Declared::Derived,
        decisions: Decisions::Rows,
        specs: (1..=2)
            .map(|n| GenSpec {
                prefix_of: pool,
                number: n,
                status: Status::Open,
                section: u8::try_from(n - 1).unwrap(),
                form: Form::Proper,
            })
            .collect(),
    };
    write_project(
        dir,
        &GenProject {
            segs: vec![seg(1), seg(2), seg(3), seg(4)],
            blocks: vec![],
            citations: vec![],
        },
    );
}

fn ids(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    out.sort();
    out
}

/// Every file under `root` with its contents, to show a call changed nothing.
fn snapshot(root: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push((
                    p.to_string_lossy().into_owned(),
                    fs::read_to_string(&p).unwrap_or_default(),
                ));
            }
        }
    }
    out.sort();
    out
}

// ── MCP: protocol and errors ──────────────────────────────────────────

// @spec MCP-001
#[test]
fn mcp_lists_its_tools_with_input_schemas() {
    let mut m = Mcp::start();
    let tools = m.tools();
    assert_eq!(tools.len(), 22, "{tools:#?}");
    assert!(tools.iter().all(|t| t["inputSchema"]["type"] == "object"));
}

// @spec MCP-010
#[test]
fn mcp_failed_call_sets_is_error() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let mut m = Mcp::start();
    let r = m.call(
        "lid_add_spec",
        &json!({"project_root": dir.path(), "segment_id": "task", "spec_id": "TASK-001", "text": "The system shall x."}),
    );
    assert!(r.text.contains("already exists"), "{}", r.text);
    assert!(
        r.is_error,
        "duplicate spec should be a tool error: {:?}",
        r.raw
    );
}

// @spec MCP-011
#[test]
fn mcp_failed_write_changes_no_file() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let before = snapshot(dir.path());
    let mut m = Mcp::start();
    let r = m.call(
        "lid_add_spec",
        &json!({"project_root": dir.path(), "segment_id": "task", "spec_id": "TASK-001", "text": "dup"}),
    );
    assert!(r.failed());
    assert_eq!(before, snapshot(dir.path()));
}

// @spec MCP-012
#[test]
fn mcp_non_project_path_fails() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Mcp::start();
    let r = m.call("lid_status", &json!({"project_root": dir.path()}));
    assert!(r.failed(), "{}", r.text);
}

// ── MCP: lid_check ────────────────────────────────────────────────────

fn with_findings(dir: &Path) {
    adversarial(dir);
    // An orphan citation (error, with a line) and an implemented, untested spec.
    write(dir, "tests/t.rs", "\n\n// @spec TASK-999\n");
}

// @spec MCP-020
#[test]
fn mcp_check_rejects_unknown_check_id() {
    let dir = tempfile::tempdir().unwrap();
    with_findings(dir.path());
    let mut m = Mcp::start();
    let r = m.call(
        "lid_check",
        &json!({"project_root": dir.path(), "checks": ["reverse_orphan"]}),
    );
    assert!(
        r.failed(),
        "snake_case check ID should be rejected, got: {}",
        r.text
    );
    // lidc rejects the same input.
    let out = cli::run(&[
        "--root",
        dir.path().to_str().unwrap(),
        "check",
        "--only",
        "reverse_orphan",
    ]);
    assert_eq!(out.status.code(), Some(2));
}

// @spec MCP-021
#[test]
fn mcp_check_findings_carry_lines() {
    let dir = tempfile::tempdir().unwrap();
    with_findings(dir.path());
    let mut m = Mcp::start();
    let v = m
        .call(
            "lid_check",
            &json!({"project_root": dir.path(), "checks": ["reverse-orphan"]}),
        )
        .json();
    let f = &v["findings"][0];
    assert_eq!(f["location"]["line"], 3, "{f}");
}

// @spec MCP-022
#[test]
fn mcp_check_total_counts_every_finding() {
    let dir = tempfile::tempdir().unwrap();
    with_findings(dir.path());
    // An arrow doc heading that is neither HLD/LLD/EARS/Tests/Code: an info finding.
    let doc = dir.path().join("docs/arrows/task/overview.md");
    let text =
        fs::read_to_string(&doc).unwrap() + "\n### Notes\n- `docs/intent/task/task-specs.md`\n";
    fs::write(doc, text).unwrap();
    let mut m = Mcp::start();
    let v = m
        .call("lid_check", &json!({"project_root": dir.path()}))
        .json();
    let n = v["findings"].as_array().unwrap().len();
    assert!(
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["severity"] == "info"),
        "fixture needs an info finding: {v}"
    );
    assert_eq!(v["total"], n, "{v}");
}

// @spec MCP-023
#[test]
fn mcp_check_reports_discovered_root() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let sub = dir.path().join("docs/intent");
    let mut m = Mcp::start();
    let v = m.call("lid_check", &json!({"project_root": sub})).json();
    assert_eq!(
        v["root"],
        dir.path()
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .as_ref()
    );
}

// @spec XS-010
// @spec XS-011
#[test]
fn check_json_has_root_relative_paths_and_stable_ids() {
    let dir = tempfile::tempdir().unwrap();
    with_findings(dir.path());
    let mut m = Mcp::start();
    let mut both = || {
        let cli_v = cli::check_json(dir.path());
        let mcp_v = m
            .call("lid_check", &json!({"project_root": dir.path()}))
            .json();
        (cli_v["findings"].clone(), mcp_v["findings"].clone())
    };
    let orphan = |findings: &Value| {
        findings
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["check"] == "reverse-orphan")
            .cloned()
            .unwrap()
    };
    let (cli_f, mcp_f) = both();
    let canonical = dir.path().canonicalize().unwrap();
    for findings in [&cli_f, &mcp_f] {
        let text = findings.to_string();
        for root in [dir.path(), canonical.as_path()] {
            assert!(!text.contains(root.to_str().unwrap()), "{text}");
        }
        assert_eq!(orphan(findings)["location"]["path"], "tests/t.rs");
    }
    let id_list = |findings: &Value| {
        let mut ids: Vec<String> = findings
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].as_str().unwrap().to_owned())
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(id_list(&cli_f), id_list(&mcp_f));
    let id = orphan(&cli_f)["id"].clone();

    write(dir.path(), "tests/t.rs", "\n\n\n\n// @spec TASK-999\n");
    let (cli_moved, mcp_moved) = both();
    for moved in [orphan(&cli_moved), orphan(&mcp_moved)] {
        assert_eq!(moved["location"]["line"], 5, "{moved}");
        assert_eq!(moved["id"], id, "{moved}");
    }

    write(dir.path(), "tests/t.rs", "\n\n// @spec TASK-998\n");
    let (other, _) = both();
    assert_ne!(orphan(&other)["id"], id);
}

// @spec XS-011
#[test]
fn copies_of_a_finding_get_the_same_numbered_ids_from_both_front_ends() {
    let dir = tempfile::tempdir().unwrap();
    with_findings(dir.path());
    write(
        dir.path(),
        "tests/t.rs",
        "// @spec TASK-999\n\n\n// @spec TASK-999\n",
    );
    let orphans = |v: &Value| {
        let mut ids: Vec<(i64, String)> = v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["check"] == "reverse-orphan")
            .map(|f| {
                (
                    f["location"]["line"].as_i64().unwrap(),
                    f["id"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        ids.sort();
        ids
    };
    let cli_ids = orphans(&cli::check_json(dir.path()));
    let mcp_ids = orphans(
        &Mcp::start()
            .call("lid_check", &json!({"project_root": dir.path()}))
            .json(),
    );

    assert_eq!(cli_ids, mcp_ids);
    let [(1, first), (4, second)] = cli_ids.as_slice() else {
        panic!("expected orphans at lines 1 and 4: {cli_ids:?}");
    };
    assert_eq!(*second, format!("{first}-2"));
}

/// Every `file` and `path` string in `v`, however deep.
fn path_fields(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Array(items) => items.iter().for_each(|i| path_fields(i, out)),
        Value::Object(map) => {
            for (k, val) in map {
                match val.as_str() {
                    Some(s) if k == "file" || k == "path" => out.push(s.to_owned()),
                    _ => path_fields(val, out),
                }
            }
        }
        _ => {}
    }
}

// @spec XS-014
#[test]
fn every_query_output_path_is_root_relative() {
    let dir = tempfile::tempdir().unwrap();
    with_findings(dir.path());
    write(dir.path(), "tests/u.rs", "// @spec TASK-001\n");
    write(
        dir.path(),
        "docs/intent/task/decisions/store.md",
        "# Store\n\nUse a file.\n",
    );
    write(dir.path(), "docs/decisions/arch.md", "# Architecture\n");
    let root = json!(dir.path());
    let mut m = Mcp::start();
    let mut outputs: Vec<(String, Value)> = [
        ("lid_list_specs", json!({"project_root": root})),
        (
            "lid_find_spec_references",
            json!({"project_root": root, "spec_id": "TASK-001"}),
        ),
        (
            "lid_next_spec_id",
            json!({"project_root": root, "segment_id": "task"}),
        ),
        (
            "lid_get_segment",
            json!({"project_root": root, "segment_id": "task"}),
        ),
        ("lid_search", json!({"project_root": root, "query": "task"})),
        ("lid_list_decisions", json!({"project_root": root})),
    ]
    .into_iter()
    .map(|(tool, input)| {
        let r = m.call(tool, &input);
        assert!(!r.failed(), "{tool}: {}", r.text);
        (tool.to_owned(), r.json())
    })
    .collect();
    let out = cli::run(&[
        "--root",
        dir.path().to_str().unwrap(),
        "--json",
        "decisions",
    ]);
    outputs.push((
        "lidc decisions".to_owned(),
        serde_json::from_slice(&out.stdout).unwrap(),
    ));

    for (what, v) in &outputs {
        let mut found = Vec::new();
        path_fields(v, &mut found);
        assert_ne!(found.len(), 0, "{what} gave no paths: {v}");
        for p in found {
            assert!(
                !Path::new(&p).is_absolute() && !p.contains('\\'),
                "{what}: {p} is not root-relative"
            );
            assert!(dir.path().join(&p).exists(), "{what}: {p} does not exist");
        }
    }
}

// @spec XS-011
#[test]
fn a_baselined_copy_keeps_its_id_in_both_front_ends() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    with_findings(root);
    write(root, "tests/t.rs", "// @spec TASK-999\n");
    let out = cli::run(&[
        "--root",
        root.to_str().unwrap(),
        "check",
        "--write-baseline",
        root.join("lid-baseline.json").to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{out:?}");
    write(
        root,
        "tests/t.rs",
        "// @spec TASK-999\n\n\n// @spec TASK-999\n",
    );
    let orphans = |v: &Value| -> Vec<(i64, String)> {
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["check"] == "reverse-orphan")
            .map(|f| {
                (
                    f["location"]["line"].as_i64().unwrap(),
                    f["id"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let without = orphans(&cli::check_json(root));
    let [(1, first), (4, second)] = without.as_slice() else {
        panic!("expected orphans at lines 1 and 4: {without:?}");
    };
    assert_eq!(*second, format!("{first}-2"));

    let cli_out = cli::run(&[
        "--root",
        root.to_str().unwrap(),
        "--json",
        "check",
        "--baseline",
        root.join("lid-baseline.json").to_str().unwrap(),
    ]);
    let cli_with: Value = serde_json::from_slice(&cli_out.stdout).unwrap();
    let mcp_with = Mcp::start()
        .call(
            "lid_check",
            &json!({"project_root": root, "baseline": "lid-baseline.json"}),
        )
        .json();

    for (surface, v) in [("lidc", &cli_with), ("lid-mcp", &mcp_with)] {
        assert_eq!(orphans(v), [(4, second.clone())], "{surface}: {v}");
    }
}

// ── MCP: file tools stay inside the project ───────────────────────────

// @spec MCP-030
#[test]
fn mcp_read_file_refuses_absolute_path_outside_root() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret.txt");
    fs::write(&secret, "TOP-SECRET").unwrap();
    let mut m = Mcp::start();
    for tool in ["lid_read_file", "lid_get_decision"] {
        let r = m.call(tool, &json!({"project_root": dir.path(), "path": secret}));
        assert!(
            !r.text.contains("TOP-SECRET"),
            "{tool} read a file outside the project"
        );
        assert!(r.failed(), "{tool}: {}", r.text);
    }
}

// @spec MCP-031
#[cfg(unix)]
#[test]
fn mcp_read_file_refuses_symlink_escape() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.txt"), "TOP-SECRET").unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("docs/link")).unwrap();
    // `lid_get_decision` reads decision docs: put the link where one would be.
    std::os::unix::fs::symlink(outside.path(), dir.path().join("docs/decisions")).unwrap();
    let mut m = Mcp::start();
    for (tool, path) in [
        ("lid_read_file", "docs/link/secret.txt"),
        ("lid_get_decision", "docs/decisions/secret.txt"),
    ] {
        let r = m.call(tool, &json!({"project_root": dir.path(), "path": path}));
        assert!(
            !r.text.contains("TOP-SECRET"),
            "{tool} followed a symlink out of the project"
        );
        assert!(r.failed(), "{tool}: {}", r.text);
    }
}

// @spec MCP-033
#[test]
fn mcp_file_tools_require_a_lid_project() {
    let not_a_project = tempfile::tempdir().unwrap();
    fs::write(not_a_project.path().join("secret.txt"), "TOP-SECRET").unwrap();
    let mut m = Mcp::start();
    for tool in ["lid_read_file", "lid_get_decision"] {
        let r = m.call(
            tool,
            &json!({"project_root": not_a_project.path(), "path": "secret.txt"}),
        );
        assert!(
            !r.text.contains("TOP-SECRET"),
            "{tool} read from a directory that is not a LID project"
        );
        assert!(r.failed(), "{tool}: {}", r.text);
    }
}

// @spec MCP-032
#[test]
fn mcp_read_file_resolves_against_discovered_root() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let mut m = Mcp::start();
    let r = m.call(
        "lid_read_file",
        &json!({"project_root": dir.path().join("docs/intent"), "path": "docs/arrows/index.yaml"}),
    );
    assert!(r.text.starts_with("schema_version"), "{}", r.text);
}

// ── MCP: segment and spec lookups ─────────────────────────────────────

// @spec MCP-040
#[test]
fn mcp_list_specs_filters_by_segment_ownership() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let mut m = Mcp::start();
    let v = m
        .call(
            "lid_list_specs",
            &json!({"project_root": dir.path(), "segment_id": "prior-src"}),
        )
        .json();
    assert_eq!(ids(&v), ["PRIOR-SRC-001", "PRIOR-SRC-002"]);
    let v = m
        .call(
            "lid_list_specs",
            &json!({"project_root": dir.path(), "segment_id": "task"}),
        )
        .json();
    assert_eq!(ids(&v), ["TASK-001", "TASK-002"]);
}

// @spec MCP-041
#[test]
fn mcp_get_segment_returns_only_its_own_specs() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let mut m = Mcp::start();
    let v = m
        .call(
            "lid_get_segment",
            &json!({"project_root": dir.path(), "segment_id": "task"}),
        )
        .json();
    assert_eq!(ids(&v["specs"]), ["TASK-001", "TASK-002"]);
}

// @spec MCP-042
#[test]
fn mcp_get_segment_follows_declared_prefix() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    // LID 1.4 style: folder `task-tracker`, IDs `TT-*`, prefix declared in the specs file.
    write(
        dir.path(),
        "docs/intent/task-tracker/task-tracker-specs.md",
        "---\nprefix: TT\n---\n\n# task-tracker specs\n\n- [ ] **TT-001**: The system shall track.\n",
    );
    let mut m = Mcp::start();
    let v = m
        .call(
            "lid_get_segment",
            &json!({"project_root": dir.path(), "segment_id": "task-tracker"}),
        )
        .json();
    assert_eq!(ids(&v["specs"]), ["TT-001"]);
}

// @spec MCP-043
#[test]
fn mcp_list_specs_entries_carry_lines() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let mut m = Mcp::start();
    let v = m
        .call(
            "lid_list_specs",
            &json!({"project_root": dir.path(), "segment_id": "task"}),
        )
        .json();
    assert!(v[0]["line"].is_u64(), "{v}");
}

// ── MCP: writes ───────────────────────────────────────────────────────

// @spec MCP-050
#[test]
fn mcp_add_spec_rejects_unknown_segment() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let mut m = Mcp::start();
    let r = m.call(
        "lid_add_spec",
        &json!({"project_root": dir.path(), "segment_id": "tsak", "spec_id": "TSAK-001", "text": "The system shall x."}),
    );
    assert!(r.failed(), "{}", r.text);
    assert!(
        !dir.path().join("docs/intent/tsak").exists(),
        "created a folder for an unknown segment"
    );
}

// @spec MCP-051
#[test]
fn mcp_add_spec_rejects_foreign_prefix() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    // No declared prefix: the path-derived prefix TASK is the effective one.
    write(
        dir.path(),
        "docs/intent/task/task-specs.md",
        "# task specs\n\n- [ ] **TASK-001**: The system shall x.\n",
    );
    let mut m = Mcp::start();
    let r = m.call(
        "lid_add_spec",
        &json!({"project_root": dir.path(), "segment_id": "task", "spec_id": "PRIOR-SRC-009", "text": "The system shall y."}),
    );
    assert!(r.failed(), "{}", r.text);
}

// @spec MCP-052
#[test]
fn mcp_add_spec_places_spec_in_section() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let mut m = Mcp::start();
    let r = m.call(
        "lid_add_spec",
        &json!({"project_root": dir.path(), "segment_id": "task", "spec_id": "TASK-003",
                "text": "The system shall z.", "section": "Section 0"}),
    );
    assert!(!r.failed(), "{}", r.text);
    let text = fs::read_to_string(dir.path().join("docs/intent/task/task-specs.md")).unwrap();
    let new = text.find("TASK-003").unwrap();
    let next_section = text.find("## Section 1").unwrap();
    assert!(
        new < next_section,
        "TASK-003 was not placed under Section 0:\n{text}"
    );
}

// @spec MCP-053
#[test]
fn mcp_append_to_design_doc_stub_matches_init_scaffold() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    fs::remove_file(dir.path().join("docs/intent/task/task-design.md")).unwrap();
    let mut m = Mcp::start();
    let r = m.call(
        "lid_append_to_design_doc",
        &json!({"project_root": dir.path(), "segment_id": "task", "content": "## Notes\n\nSome notes."}),
    );
    assert!(!r.failed(), "{}", r.text);
    let doc = fs::read_to_string(dir.path().join("docs/intent/task/task-design.md")).unwrap();
    // The table `lidc init` scaffolds (crates/lid-core/src/scaffold.rs).
    assert!(
        doc.contains(
            "## Decisions & Alternatives\n\n| Decision | Chosen | Alternatives | Rationale |"
        ),
        "{doc}"
    );
    // The whole stub, so its title and Overview cannot drift from init's.
    assert!(
        doc.starts_with(&lid_core::scaffold::design_stub("task")),
        "{doc}"
    );
    assert!(doc.ends_with("Some notes.\n"), "{doc}");
}

// @spec MCP-076
#[test]
fn mcp_append_to_design_doc_adds_headless_content_to_the_last_section() {
    // On a new doc the last section is the scaffold's Decisions &
    // Alternatives, so a table without its own heading is read as decisions.
    let decisions_finding = |content: &str| {
        let dir = tempfile::tempdir().unwrap();
        adversarial(dir.path());
        fs::remove_file(dir.path().join("docs/intent/task/task-design.md")).unwrap();
        let mut m = Mcp::start();
        let r = m.call(
            "lid_append_to_design_doc",
            &json!({"project_root": dir.path(), "segment_id": "task", "content": content}),
        );
        assert!(!r.failed(), "{}", r.text);
        let v = m
            .call("lid_check", &json!({"project_root": dir.path()}))
            .json();
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| {
                f["check"] == "lld-decisions"
                    && f["location"]["path"] == "docs/intent/task/task-design.md"
            })
            .map(|f| f["message"].as_str().unwrap().to_owned())
    };
    let table = "| Endpoint | Method |\n|---|---|\n| /a | GET |";

    assert_eq!(decisions_finding(table), None);
    let under_heading = decisions_finding(&format!("## Endpoints\n\n{table}")).unwrap();
    assert!(
        under_heading.contains("table with no rows yet"),
        "{under_heading}"
    );
}

// @spec MCP-054
#[test]
fn mcp_write_then_external_edit_is_seen() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let mut m = Mcp::start();
    let r = m.call(
        "lid_add_spec",
        &json!({"project_root": dir.path(), "segment_id": "task", "spec_id": "TASK-003", "text": "The system shall z."}),
    );
    assert!(!r.failed(), "{}", r.text);
    // An agent's own edit tool cites it; the next query must see the citation.
    write(dir.path(), "tests/new.rs", "// @spec TASK-003\n");
    let refs = m
        .call(
            "lid_find_spec_references",
            &json!({"project_root": dir.path(), "spec_id": "TASK-003"}),
        )
        .json();
    assert_eq!(refs["citations"].as_array().unwrap().len(), 1, "{refs}");
}

// @spec MCP-060
#[test]
fn mcp_offers_next_spec_id() {
    let mut m = Mcp::start();
    let names: Vec<String> = m
        .tools()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    assert!(names.iter().any(|n| n == "lid_next_spec_id"), "{names:?}");
}

// @spec MCP-061
#[test]
fn mcp_instructions_match_stateless_registry() {
    let m = Mcp::start();
    let instructions = m.init["instructions"].as_str().unwrap_or_default();
    assert!(!instructions.contains("register"), "{instructions}");
}

// ── CLI ───────────────────────────────────────────────────────────────

// @spec CLI-001
#[test]
fn cli_exit_codes() {
    let dir = tempfile::tempdir().unwrap();
    with_findings(dir.path());
    let root = dir.path().to_str().unwrap();
    assert_eq!(cli::run(&["--root", root, "check"]).status.code(), Some(1));
    assert_eq!(
        cli::run(&["--root", root, "check", "--only", "dag"])
            .status
            .code(),
        Some(0)
    );
    assert_eq!(
        cli::run(&["--root", root, "check", "--only", "nope"])
            .status
            .code(),
        Some(2)
    );
}

// @spec CLI-002
#[test]
fn cli_json_findings_carry_path_and_line() {
    let dir = tempfile::tempdir().unwrap();
    with_findings(dir.path());
    let v = cli::check_json(dir.path());
    let orphan = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["check"] == "reverse-orphan")
        .unwrap();
    assert!(
        orphan["location"]["path"]
            .as_str()
            .unwrap()
            .ends_with("tests/t.rs")
    );
    assert_eq!(orphan["location"]["line"], 3);
}

// @spec CLI-010
#[test]
fn cli_json_errors_are_json() {
    let dir = tempfile::tempdir().unwrap();
    let out = cli::run(&["--root", dir.path().to_str().unwrap(), "--json", "check"]);
    assert_eq!(out.status.code(), Some(2));
    let body = if out.stdout.is_empty() {
        &out.stderr
    } else {
        &out.stdout
    };
    let v: Result<Value, _> = serde_json::from_slice(body);
    assert!(v.is_ok(), "not JSON: {}", String::from_utf8_lossy(body));
}

// @spec CLI-011
#[test]
fn cli_init_honours_json() {
    let dir = tempfile::tempdir().unwrap();
    let out = cli::run(&["--root", dir.path().to_str().unwrap(), "--json", "init"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Result<Value, _> = serde_json::from_slice(&out.stdout);
    assert!(
        v.is_ok(),
        "not JSON: {}",
        String::from_utf8_lossy(&out.stdout)
    );
}

// @spec CLI-012
#[test]
fn cli_has_spec_query() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let root = dir.path().to_str().unwrap();
    let out = cli::run(&["--root", root, "--json", "specs", "--prefix", "TASK"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    // Exactly TASK-*, not TASK-TRACKER-*: the prefix is matched whole.
    assert_eq!(ids(&v), ["TASK-001", "TASK-002"]);
    for e in v.as_array().unwrap() {
        assert_eq!(e["file"], "docs/intent/task/task-specs.md", "{e}");
        assert!(e["line"].as_u64().unwrap() > 0, "{e}");
    }
    let out = cli::run(&[
        "--root",
        root,
        "--json",
        "specs",
        "--segment",
        "task",
        "--status",
        "open",
        "--no-text",
    ]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(ids(&v), ["TASK-001", "TASK-002"]);
    assert!(v[0].get("text").is_none(), "{v}");
    for bad in [
        vec!["specs", "--segment", "tsak"],
        vec!["specs", "TASK-999"],
        vec!["specs", "--status", "done"],
    ] {
        let mut args = vec!["--root", root, "--json"];
        args.extend(bad.iter().copied());
        let out = cli::run(&args);
        assert_eq!(out.status.code(), Some(2), "{bad:?}");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(v["error"]["message"].is_string(), "{bad:?}: {v}");
    }
}

// @spec CLI-013
#[test]
fn cli_next_id_honours_high_water_mark_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    write(
        dir.path(),
        "docs/intent/task/task-specs.md",
        "---\nprefix: TASK\nnext: 4\n---\n\n# task specs\n\n- [ ] **TASK-001**: a.\n- [ ] **TASK-002**: b.\n",
    );
    let root = dir.path().to_str().unwrap();
    let before = snapshot(dir.path());
    let out = cli::run(&["--root", root, "next-id", "task"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "TASK-004");
    let out = cli::run(&["--root", root, "--json", "next-id", "task"]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v,
        json!({"spec_id": "TASK-004", "file": "docs/intent/task/task-specs.md"})
    );
    assert_eq!(before, snapshot(dir.path()), "next-id changed a file");
    assert_eq!(
        cli::run(&["--root", root, "next-id", "tsak"]).status.code(),
        Some(2)
    );
}

// @spec CLI-014
#[test]
fn cli_refs_reports_kinds_and_skips_false_citations() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    write(dir.path(), "tests/t.rs", "// @spec TASK-001\n");
    write(dir.path(), "src/a.rs", "fn a() {} // @spec TASK-001\n");
    write(
        dir.path(),
        "src/raw.rs",
        "let s = r#\"let x = \"// @spec TASK-001\";\"#;\n",
    );
    let nested = dir.path().join("tests/fixtures/inner");
    adversarial(&nested);
    write(&nested, "tests/t.rs", "// @spec TASK-001\n");
    write(dir.path(), "src/ghost.rs", "// @spec TASK-404\n");
    let root = dir.path().to_str().unwrap();
    let out = cli::run(&["--root", root, "--json", "refs", "task-001", "TASK-404"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let got: Vec<(String, String, String, bool)> = v
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|e| {
            e["citations"].as_array().unwrap().iter().map(|c| {
                (
                    e["id"].as_str().unwrap().to_owned(),
                    c["file"].as_str().unwrap().to_owned(),
                    c["kind"].as_str().unwrap().to_owned(),
                    e["defined"].as_bool().unwrap(),
                )
            })
        })
        .collect();
    assert_eq!(
        got,
        [
            ("TASK-001".into(), "src/a.rs".into(), "code".into(), true),
            ("TASK-001".into(), "tests/t.rs".into(), "test".into(), true),
            (
                "TASK-404".into(),
                "src/ghost.rs".into(),
                "code".into(),
                false
            ),
        ]
    );
    let out = cli::run(&[
        "--root", root, "--json", "refs", "task-001", "--kind", "test",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v,
        json!([{
            "id": "TASK-001",
            "defined": true,
            "citations": [{"file": "tests/t.rs", "line": 1, "kind": "test"}],
        }])
    );
    assert_eq!(
        cli::run(&["--root", root, "refs", "nope"]).status.code(),
        Some(2)
    );
}

// @spec MCP-073
// @spec XS-007
#[test]
fn refs_tell_an_undefined_id_from_an_uncited_one() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let root = dir.path().to_str().unwrap();
    let out = cli::run(&["--root", root, "--json", "refs", "TASK-001", "TASK-404"]);
    assert!(out.status.success());
    let cli_v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        cli_v,
        json!([
            {"id": "TASK-001", "defined": true, "citations": []},
            {"id": "TASK-404", "defined": false, "citations": []},
        ])
    );
    let mut m = Mcp::start();
    for (i, id) in ["TASK-001", "TASK-404"].into_iter().enumerate() {
        let r = m.call(
            "lid_find_spec_references",
            &json!({"project_root": root, "spec_id": id}),
        );
        assert_eq!(r.json(), cli_v[i], "{id}");
    }
}

// @spec MCP-074
#[test]
fn listing_the_specs_of_a_segment_without_a_specs_file_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let task_specs = dir.path().join("docs/intent/task/task-specs.md");
    assert!(task_specs.exists());
    fs::remove_file(task_specs).unwrap();
    let root = dir.path().to_str().unwrap();
    let out = cli::run(&["--root", root, "--json", "specs", "--segment", "task"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("segment 'task' has no specs file"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let mut m = Mcp::start();
    let r = m.call(
        "lid_list_specs",
        &json!({"project_root": root, "segment_id": "task"}),
    );
    assert!(r.failed(), "{}", r.text);
    assert!(
        r.text.contains("segment 'task' has no specs file"),
        "{}",
        r.text
    );
}

// @spec CLI-015
#[test]
fn cli_explain_every_check() {
    let out = cli::run(&["--json", "explain"]);
    let list: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(list.as_array().unwrap().len(), lid_core::CheckId::ALL.len());
    for id in lid_core::CheckId::ALL {
        let out = cli::run(&["--json", "explain", id.as_str()]);
        assert!(out.status.success(), "{id}");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["id"], id.as_str());
        assert!(v["details"].as_str().unwrap().len() > 40, "{v}");
        let e = id.explain();
        assert_eq!(v["severity"], e.severity, "{id}");
        assert_eq!(v["summary"], e.summary, "{id}");
        assert_eq!(v["details"], e.details, "{id}");
    }
    let out = cli::run(&["--json", "explain", "reverse_orphan"]);
    assert_eq!(out.status.code(), Some(2));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("reverse-orphan"),
        "{v}"
    );
}

// @spec CLI-016
#[test]
fn cli_impact_maps_files_to_segments_and_dependents() {
    let dir = tempfile::tempdir().unwrap();
    // task blocks prior-src, which blocks prior-srch.
    let seg = |pool: usize| GenSeg {
        pool,
        declared: Declared::Derived,
        decisions: Decisions::Rows,
        specs: vec![GenSpec {
            prefix_of: pool,
            number: 1,
            status: Status::Open,
            section: 0,
            form: Form::Proper,
        }],
    };
    write_project(
        dir.path(),
        &GenProject {
            segs: vec![seg(1), seg(3), seg(4)],
            blocks: vec![(0, 1), (1, 2)],
            citations: vec![],
        },
    );
    write(dir.path(), "tests/t.rs", "// @spec TASK-001\n");
    let root = dir.path().to_str().unwrap();
    let out = cli::run(&[
        "--root",
        root,
        "--json",
        "impact",
        "tests/t.rs",
        "README.md",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["files"][0]["path"], "tests/t.rs");
    assert_eq!(v["specs"], json!(["TASK-001"]));
    assert_eq!(v["segments"], json!(["task"]));
    assert_eq!(v["dependents"], json!(["prior-src"]));
    assert_eq!(v["unmapped"], json!(["README.md"]));
    let out = cli::run(&[
        "--root",
        root,
        "--json",
        "impact",
        "--transitive",
        "tests/t.rs",
    ]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["dependents"], json!(["prior-src", "prior-srch"]));
}

// @spec MCP-062
#[test]
fn mcp_impact_matches_cli() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    write(
        dir.path(),
        "tests/t.rs",
        "// @spec TASK-001, PRIOR-SRCH-002\n",
    );
    let root = dir.path().to_str().unwrap();
    let files = [
        "tests/t.rs",
        "docs/intent/task-tracker/task-tracker-design.md",
        "nope.txt",
    ];
    let mut args = vec!["--root", root, "--json", "impact"];
    args.extend(files);
    let cli_v: Value = serde_json::from_slice(&cli::run(&args).stdout).unwrap();
    let mut m = Mcp::start();
    let r = m.call(
        "lid_impact",
        &json!({"project_root": dir.path(), "files": files}),
    );
    assert!(!r.failed(), "{}", r.text);
    assert_eq!(r.json(), cli_v);
}

// @spec MCP-063
#[test]
fn mcp_serves_check_explanations_as_resources() {
    let mut m = Mcp::start();
    let list = m.request("resources/list", &json!({}));
    let uris: Vec<&str> = list["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["uri"].as_str().unwrap())
        .collect();
    assert_eq!(uris.len(), lid_core::CheckId::ALL.len(), "{list}");
    assert!(uris.contains(&"lid://checks/dag"), "{uris:?}");
    for id in lid_core::CheckId::ALL {
        let uri = format!("lid://checks/{id}");
        let read = m.request("resources/read", &json!({ "uri": uri }));
        let text = read["contents"][0]["text"].as_str().unwrap();
        let e = id.explain();
        let want = format!(
            "# `{id}`\n\n**Severity:** {}\n\n{}\n\n{}\n",
            e.severity, e.summary, e.details
        );
        assert_eq!(text, want, "{uri}");
    }
    let missing = m.request("resources/read", &json!({"uri": "lid://checks/nope"}));
    assert!(missing.get("error").is_some(), "{missing}");
}

// ── Core ──────────────────────────────────────────────────────────────

// @spec CORE-010
#[test]
fn core_reads_prefix_from_lld() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    write(
        dir.path(),
        "docs/intent/task-tracker/task-tracker-design.md",
        "---\nprefix: TT\n---\n\n# task-tracker design\n\n## Decisions & Alternatives\n\n| D | C | A |\n|---|---|---|\n| a | b | c |\n",
    );
    write(
        dir.path(),
        "docs/intent/task-tracker/task-tracker-specs.md",
        "# task-tracker specs\n\n- [ ] **TT-001**: The system shall track.\n",
    );
    let repo = lid_core::LidRepo::discover(dir.path()).unwrap();
    let sf = repo.segment_spec_file("task-tracker").unwrap();
    assert_eq!(repo.effective_prefix(sf).as_deref(), Some("TT"));
}

// @spec CORE-011
#[test]
fn core_next_spec_id_honours_recorded_high_water_mark() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    // TASK-003 was issued and later deleted; the file records `next: 4`.
    write(
        dir.path(),
        "docs/intent/task/task-specs.md",
        "---\nprefix: TASK\nnext: 4\n---\n\n# task specs\n\n- [ ] **TASK-001**: a.\n- [ ] **TASK-002**: b.\n",
    );
    let repo = lid_core::LidRepo::discover(dir.path()).unwrap();
    let file = repo.segment_spec_file("task").unwrap();
    assert_eq!(repo.next_spec_id(file).unwrap().as_str(), "TASK-004");
}

// @spec CORE-012
#[test]
fn core_raw_string_mentions_are_not_citations() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    write(
        dir.path(),
        "tests/raw.rs",
        "#[test]\nfn t() {\n    let s = r#\"let x = \"// @spec TASK-404\";\"#;\n    assert!(!s.is_empty());\n}\n",
    );
    let repo = lid_core::LidRepo::discover(dir.path()).unwrap();
    let cited: Vec<_> = repo
        .citations
        .iter()
        .filter(|c| c.id.as_str() == "TASK-404")
        .collect();
    assert!(
        cited.is_empty(),
        "raw-string fixture text was read as a citation: {cited:?}"
    );
}

// @spec CORE-018
#[test]
fn core_mentions_inside_multi_line_strings_are_not_citations() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    write(
        dir.path(),
        "tests/fixture.rs",
        "#[test]\nfn t() {\n    let s = \"\\\n// @spec TASK-404\n\";\n    // @spec TASK-001\n    assert!(!s.is_empty());\n}\n",
    );
    write(
        dir.path(),
        "tests/demo.kt",
        "val demo = \"\"\"\n    // @spec TASK-405\n\"\"\"\n",
    );
    let repo = lid_core::LidRepo::discover(dir.path()).unwrap();
    let ids: Vec<&str> = repo
        .citations
        .iter()
        .filter(|c| c.file.ends_with("fixture.rs") || c.file.ends_with("demo.kt"))
        .map(|c| c.id.as_str())
        .collect();
    assert_eq!(
        ids,
        ["TASK-001"],
        "multi-line string text was read as a citation"
    );
}

// @spec CORE-013
#[test]
fn core_nested_project_is_not_scanned() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let nested = dir.path().join("tests/fixtures/inner");
    adversarial(&nested);
    write(&nested, "tests/t.rs", "// @spec INNER-001\n");
    write(dir.path(), "tests/outer.rs", "// @spec TASK-001\n");
    let repo = lid_core::LidRepo::discover(dir.path()).unwrap();
    let nested = nested.canonicalize().unwrap();
    assert!(
        repo.citations
            .iter()
            .any(|c| c.file.starts_with(&repo.root)),
        "no citations at all"
    );
    assert!(
        repo.citations.iter().all(|c| !c.file.starts_with(&nested)),
        "citations from the nested project were loaded"
    );
}

// @spec MCP-055
#[test]
fn mcp_add_spec_rejects_id_owned_by_a_longer_prefix() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let mut m = Mcp::start();
    let r = m.call(
        "lid_add_spec",
        &json!({"project_root": dir.path(), "segment_id": "task", "spec_id": "TASK-TRACKER-009", "text": "The system shall x."}),
    );
    assert!(
        r.failed(),
        "TASK-TRACKER-009 belongs to task-tracker, not task: {}",
        r.text
    );
}

// @spec MCP-034
#[cfg(unix)]
#[test]
fn mcp_tools_do_not_echo_a_linked_index_or_stamps_file() {
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "secret", "API_KEY=TOP-SECRET\n");
    let linked_index = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(linked_index.path().join("docs/arrows")).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("secret"),
        linked_index.path().join("docs/arrows/index.yaml"),
    )
    .unwrap();
    let linked_stamps = tempfile::tempdir().unwrap();
    adversarial(linked_stamps.path());
    std::os::unix::fs::symlink(
        outside.path().join("secret"),
        linked_stamps.path().join("docs/arrows/stamps.yaml"),
    )
    .unwrap();
    let mut m = Mcp::start();
    for (tool, root) in [
        ("lid_list_segments", linked_index.path()),
        ("lid_check", linked_stamps.path()),
    ] {
        let r = m.call(tool, &json!({"project_root": root}));
        assert!(!r.text.contains("TOP-SECRET"), "{tool}: {}", r.text);
    }
}

// @spec MCP-034
#[test]
fn mcp_tools_return_no_spec_text_from_outside_the_project() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("proj");
    write(
        parent.path(),
        "other/secret.md",
        "- [x] **SEC-001**: The system shall leak TOP-SECRET.\n",
    );
    write(
        &root,
        "docs/arrows/index.yaml",
        "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
    );
    write(
        &root,
        "docs/arrows/auth.md",
        "# auth\n\n## References\n\n### EARS\n- docs/specs/auth-specs.md\n- ../other/secret.md\n",
    );
    write(
        &root,
        "docs/specs/auth-specs.md",
        "- [x] **AUTH-001**: The system shall log in.\n",
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        parent.path().join("other/secret.md"),
        root.join("docs/specs/linked.md"),
    )
    .unwrap();
    let mut m = Mcp::start();
    for (tool, args) in [
        (
            "lid_search",
            json!({"project_root": root, "query": "system shall"}),
        ),
        (
            "lid_list_specs",
            json!({"project_root": root, "include_text": true}),
        ),
        (
            "lid_get_segment",
            json!({"project_root": root, "segment_id": "auth"}),
        ),
    ] {
        let r = m.call(tool, &args);
        // The in-project spec is served, so an empty or failed reply can't pass.
        assert!(r.text.contains("AUTH-001"), "{tool}: {}", r.text);
        assert!(!r.text.contains("TOP-SECRET"), "{tool}: {}", r.text);
    }
}

// @spec MCP-034
#[test]
fn mcp_file_tools_refuse_hidden_files() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    write(dir.path(), ".env", "TOKEN=TOP-SECRET\n");
    write(dir.path(), "docs/.private/notes.md", "TOP-SECRET\n");
    let mut m = Mcp::start();
    for (tool, path) in [
        ("lid_read_file", ".env"),
        ("lid_read_file", "docs/.private/notes.md"),
        ("lid_get_decision", ".env"),
    ] {
        let r = m.call(tool, &json!({"project_root": dir.path(), "path": path}));
        assert!(
            r.failed() && !r.text.contains("TOP-SECRET"),
            "{tool} {path}: {}",
            r.text
        );
    }
}

// @spec MCP-035
#[cfg(unix)]
#[test]
fn mcp_writes_refuse_symlinks_out_of_the_project() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let outside = tempfile::tempdir().unwrap();
    // A registered segment whose intent folder is a symlink leading out.
    let index = dir.path().join("docs/arrows/index.yaml");
    let text = fs::read_to_string(&index).unwrap()
        + "  leak:\n    status: MAPPED\n    detail: leak/overview.md\n";
    fs::write(&index, text).unwrap();
    write(dir.path(), "docs/arrows/leak/overview.md", "# leak\n");
    std::os::unix::fs::symlink(outside.path(), dir.path().join("docs/intent/leak")).unwrap();
    let mut m = Mcp::start();
    let r = m.call(
        "lid_add_spec",
        &json!({"project_root": dir.path(), "segment_id": "leak", "spec_id": "LEAK-001", "text": "The system shall leak."}),
    );
    assert!(r.failed(), "{}", r.text);
    let r = m.call(
        "lid_append_to_design_doc",
        &json!({"project_root": dir.path(), "segment_id": "leak", "content": "## Notes"}),
    );
    assert!(r.failed(), "{}", r.text);
    assert_eq!(
        fs::read_dir(outside.path()).unwrap().count(),
        0,
        "a write landed outside the project"
    );
}

// @spec MCP-034
#[cfg(unix)]
#[test]
fn mcp_file_tools_refuse_hidden_files_reached_through_a_symlink() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    write(dir.path(), ".env", "TOKEN=TOP-SECRET\n");
    write(dir.path(), ".git/config", "[remote]\n token = TOP-SECRET\n");
    std::os::unix::fs::symlink("../.env", dir.path().join("docs/notes.md")).unwrap();
    std::os::unix::fs::symlink("../.git", dir.path().join("docs/gitdir")).unwrap();
    let mut m = Mcp::start();
    for tool in ["lid_read_file", "lid_get_decision"] {
        for path in ["docs/notes.md", "docs/gitdir/config"] {
            let r = m.call(tool, &json!({"project_root": dir.path(), "path": path}));
            assert!(
                r.failed() && !r.text.contains("TOP-SECRET"),
                "{tool} {path}: {}",
                r.text
            );
        }
    }
}

// @spec MCP-035
#[cfg(unix)]
#[test]
fn mcp_writes_refuse_dangling_symlinks_out_of_the_project() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("docs/arrows/newseg")).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("overview.md"),
        dir.path().join("docs/arrows/newseg/overview.md"),
    )
    .unwrap();
    let mut m = Mcp::start();
    m.call(
        "lid_add_segment",
        &json!({"project_root": dir.path(), "segment_id": "newseg", "status": "UNMAPPED", "detail": "newseg/overview.md"}),
    );

    let fresh = tempfile::tempdir().unwrap();
    fs::create_dir_all(fresh.path().join("docs/arrows")).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("index.yaml"),
        fresh.path().join("docs/arrows/index.yaml"),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("AGENTS.md"),
        fresh.path().join("AGENTS.md"),
    )
    .unwrap();
    m.call("lid_init", &json!({"path": fresh.path()}));

    let linked_docs = tempfile::tempdir().unwrap();
    let docs_target = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(docs_target.path(), linked_docs.path().join("docs")).unwrap();
    m.call("lid_init", &json!({"path": linked_docs.path()}));

    let leaked: Vec<_> = fs::read_dir(outside.path())
        .unwrap()
        .chain(fs::read_dir(docs_target.path()).unwrap())
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(leaked.is_empty(), "written outside the project: {leaked:?}");
}

// @spec XS-008
#[test]
fn duplicate_findings_point_at_the_first_definition_on_every_surface() {
    let dir = tempfile::tempdir().unwrap();
    adversarial(dir.path());
    // TASK-001 again, in task-tracker's file: a duplicate of task's line.
    let tt = dir
        .path()
        .join("docs/intent/task-tracker/task-tracker-specs.md");
    let text = fs::read_to_string(&tt).unwrap() + "- [ ] **TASK-001**: again.\n";
    fs::write(&tt, text).unwrap();
    let first = "docs/intent/task/task-specs.md";

    let cli_v = cli::check_json(dir.path());
    let dup = |v: &Value| -> Value {
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| {
                f["message"]
                    .as_str()
                    .unwrap_or_default()
                    .starts_with("duplicate spec ID `TASK-001`")
            })
            .cloned()
            .unwrap_or_else(|| panic!("no duplicate finding: {v}"))
    };
    let f = dup(&cli_v);
    assert!(
        f["related"][0]["path"].as_str().unwrap().ends_with(first),
        "{f}"
    );
    assert!(f["related"][0]["line"].as_u64().unwrap() > 0, "{f}");

    let mut m = Mcp::start();
    let f = dup(&m
        .call(
            "lid_check",
            &json!({"project_root": dir.path(), "checks": ["spec-id-format"]}),
        )
        .json());
    assert!(
        f["related"][0]["path"].as_str().unwrap().ends_with(first),
        "{f}"
    );

    let published = lid_conformance::surfaces::lsp::findings(dir.path());
    let diag = published
        .raw
        .iter()
        .filter(|(uri, _)| uri.ends_with("task-tracker-specs.md"))
        .flat_map(|(_, ds)| ds.iter())
        .find(|d| {
            d["message"]
                .as_str()
                .unwrap_or_default()
                .starts_with("duplicate spec ID")
        })
        .cloned()
        .expect("no duplicate diagnostic");
    let related = &diag["relatedInformation"][0]["location"]["uri"];
    assert!(related.as_str().unwrap().ends_with(first), "{diag}");
}

// ── Project settings ──────────────────────────────────────────────────

fn with_settings(dir: &Path, settings: &str) {
    adversarial(dir);
    let index = dir.join("docs/arrows/index.yaml");
    let mut text = std::fs::read_to_string(&index).unwrap();
    text.push_str(settings);
    std::fs::write(index, text).unwrap();
}

// @spec XS-009
#[test]
fn every_surface_follows_the_project_settings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    with_settings(
        root,
        "settings:\n  checks: [reverse-orphan]\n  baseline: lid-baseline.json\n",
    );
    write(root, "src/old.rs", "// @spec TASK-901\n");
    let out = cli::run(&[
        "--root",
        root.to_str().unwrap(),
        "check",
        "--write-baseline",
        root.join("lid-baseline.json").to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{out:?}");
    write(root, "src/new.rs", "// @spec TASK-902\n");
    // An implemented spec that nothing cites: a `coverage` finding, new
    // since the baseline, that only `settings.checks` leaves out.
    let (specs, text) = snapshot(root)
        .into_iter()
        .find(|(p, _)| p.ends_with("-specs.md"))
        .unwrap();
    fs::write(&specs, text.replacen("- [ ] **", "- [x] **", 1)).unwrap();
    let only_coverage = cli::run(&[
        "--root",
        root.to_str().unwrap(),
        "check",
        "--only",
        "coverage",
    ]);
    assert!(
        String::from_utf8_lossy(&only_coverage.stdout).contains("coverage"),
        "the fixture must have a finding settings.checks filters out: {only_coverage:?}"
    );

    let expected = lid_conformance::norm::bag([(
        "reverse-orphan".to_owned(),
        "error".to_owned(),
        Some("src/new.rs".to_owned()),
        Some(1),
    )]);
    assert_eq!(cli::findings(root), expected, "lidc");
    assert_eq!(Mcp::start().findings(root), expected, "lid-mcp");
    let lsp = lid_conformance::surfaces::lsp::findings(root).diagnostics;
    assert_eq!(
        lid_conformance::norm::without_lines(&lsp),
        lid_conformance::norm::without_lines(&expected),
        "lid-lsp"
    );
}

/// Two implemented specs, each cited from its own test file, and a JUnit
/// report in which AUTH-001's test passes and AUTH-002's fails.
fn project_with_results(root: &Path, settings: &str) {
    write(
        root,
        "docs/arrows/index.yaml",
        &format!(
            "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n{settings}"
        ),
    );
    write(
        root,
        "docs/arrows/auth.md",
        "# auth\n\n## References\n\n### EARS\n\n- docs/intent/auth/auth-specs.md\n",
    );
    write(
        root,
        "docs/intent/auth/auth-specs.md",
        "# auth\n\n- [x] **AUTH-001**: The system shall log in.\n- [x] **AUTH-002**: The system shall log out.\n",
    );
    write(root, "tests/login.rs", "// @spec AUTH-001\n");
    write(root, "tests/logout.rs", "// @spec AUTH-002\n");
    write(
        root,
        "reports/junit.xml",
        "<testsuite name=\"u\">\n  <testcase name=\"a\" file=\"tests/login.rs\"/>\n  \
         <testcase name=\"b\" file=\"tests/logout.rs\"><failure message=\"no\"/></testcase>\n</testsuite>\n",
    );
}

// @spec XS-012
#[test]
fn every_surface_reads_test_results_from_the_settings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project_with_results(root, "settings:\n  results: [reports/*.xml]\n");
    let expected = lid_conformance::norm::bag([(
        "proven-coverage".to_owned(),
        "error".to_owned(),
        Some("docs/intent/auth/auth-specs.md".to_owned()),
        Some(4),
    )]);
    assert_eq!(cli::findings(root), expected, "lidc");
    assert_eq!(Mcp::start().findings(root), expected, "lid-mcp");
    let lsp = lid_conformance::surfaces::lsp::findings(root).diagnostics;
    assert_eq!(
        lid_conformance::norm::without_lines(&lsp),
        lid_conformance::norm::without_lines(&expected),
        "lid-lsp"
    );
}

#[test]
fn lsp_reports_results_and_base_it_cannot_apply_and_shows_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project_with_results(
        root,
        "settings:\n  results: [missing/*.xml]\n  base: no-such-branch\n",
    );
    write(root, "tests/orphan.rs", "// @spec AUTH-999\n");
    // Each setting not applied is an error on its line of index.yaml, as
    // `lidc check` fails on it.
    let schema = || {
        (
            "schema".to_owned(),
            "error".to_owned(),
            Some("docs/arrows/index.yaml".to_owned()),
            None,
        )
    };
    let expected = lid_conformance::norm::bag([
        (
            "reverse-orphan".to_owned(),
            "error".to_owned(),
            Some("tests/orphan.rs".to_owned()),
            Some(1),
        ),
        schema(),
        schema(),
    ]);
    let lsp = lid_conformance::surfaces::lsp::findings(root).diagnostics;
    assert_eq!(
        lid_conformance::norm::without_lines(&lsp),
        lid_conformance::norm::without_lines(&expected)
    );
}

/// Run git in `dir`, isolated from the developer's git config.
fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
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

#[test]
fn every_surface_reports_lost_links_from_settings_base() {
    if std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("git is not on PATH; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project_with_results(root, "");
    git(root, &["init", "-q"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "base"]);
    git(root, &["tag", "base"]);
    write(
        root,
        "docs/intent/auth/auth-specs.md",
        "# auth\n\n- [x] **AUTH-001**: The system shall log in.\n- [ ] **AUTH-002**: The system shall log out.\n",
    );
    fs::remove_file(root.join("tests/logout.rs")).unwrap();
    write(
        root,
        "docs/arrows/index.yaml",
        "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\nsettings:\n  base: base\n",
    );
    let expected = lid_conformance::norm::bag([(
        "lost-links".to_owned(),
        "warning".to_owned(),
        Some("docs/intent/auth/auth-specs.md".to_owned()),
        Some(4),
    )]);
    assert_eq!(cli::findings(root), expected, "lidc");
    assert_eq!(Mcp::start().findings(root), expected, "lid-mcp");
    let lsp = lid_conformance::surfaces::lsp::findings(root).diagnostics;
    assert_eq!(
        lid_conformance::norm::without_lines(&lsp),
        lid_conformance::norm::without_lines(&expected),
        "lid-lsp"
    );
}

// @spec MCP-071
#[test]
fn mcp_check_settings_results_yield_to_the_call() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project_with_results(
        root,
        "settings:\n  results: [reports/*.xml]\n  base: no-such-branch\n",
    );
    let mut m = Mcp::start();
    let checks_of = |v: &Value| -> Vec<String> {
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["check"].as_str().unwrap().to_owned())
            .collect()
    };
    // settings.base names no commit, so a call that uses it fails.
    let r = m.call("lid_check", &json!({"project_root": root}));
    assert!(r.failed(), "{}", r.text);
    let r = m.call("lid_check", &json!({"project_root": root, "base": ""}));
    assert_eq!(checks_of(&r.json()), ["proven-coverage"], "{}", r.text);
    let r = m.call(
        "lid_check",
        &json!({"project_root": root, "base": "", "results": []}),
    );
    assert_eq!(checks_of(&r.json()), Vec::<String>::new(), "{}", r.text);
    let r = m.call(
        "lid_check",
        &json!({"project_root": root, "checks": ["coverage"]}),
    );
    assert!(
        !r.failed(),
        "checks without lost-links skips settings.base: {}",
        r.text
    );
    assert_eq!(checks_of(&r.json()), Vec::<String>::new(), "{}", r.text);
}

// @spec CORE-019
#[test]
fn unusable_settings_are_reported_and_ignored() {
    let dir = tempfile::tempdir().unwrap();
    with_settings(
        dir.path(),
        "settings:\n  checks: [reverse_orphan]\n  fail_on: fatal\n  baseline: /etc/passwd\n",
    );
    let repo = lid_core::LidRepo::discover(dir.path()).unwrap();
    let keys: Vec<&str> = repo.index.problems.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(
        keys,
        ["settings.checks", "settings.fail_on", "settings.baseline"]
    );
    assert_eq!(
        repo.settings(),
        lid_core::settings::ProjectSettings::default()
    );
    let schema: usize = cli::findings(dir.path())
        .iter()
        .filter(|(k, _)| k.0 == "schema")
        .map(|(_, n)| n)
        .sum();
    assert_eq!(schema, 3, "every check runs, and schema reports the three");
}

// @spec CORE-033
#[test]
fn unusable_results_and_base_are_reported_and_ignored() {
    let dir = tempfile::tempdir().unwrap();
    with_settings(
        dir.path(),
        "settings:\n  results: [../up/*.xml, /abs.xml]\n  base: --output=x\n",
    );
    let repo = lid_core::LidRepo::discover(dir.path()).unwrap();
    let keys: Vec<&str> = repo.index.problems.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(
        keys,
        ["settings.results", "settings.results", "settings.base"]
    );
    let settings = repo.settings();
    assert!(settings.results.is_empty() && settings.base.is_none());
    let schema: usize = cli::findings(dir.path())
        .iter()
        .filter(|(k, _)| k.0 == "schema")
        .map(|(_, n)| n)
        .sum();
    assert_eq!(schema, 3, "lidc runs without them and reports the three");
}

// ── Opt-in checks ─────────────────────────────────────────────────────

/// One segment whose specs break the opt-in checks: AUTH-001 is not in an
/// EARS form, AUTH-002 states two obligations, AUTH-003 uses `fast`, and
/// none is cited from code (all are cited from a test).
fn opt_in_project(root: &Path, settings: &str) {
    write(
        root,
        "docs/arrows/index.yaml",
        &format!(
            "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n{settings}"
        ),
    );
    write(
        root,
        "docs/arrows/auth.md",
        "# auth\n\n## References\n\n### EARS\n\n- docs/intent/auth/auth-specs.md\n",
    );
    write(
        root,
        "docs/intent/auth/auth-specs.md",
        "# auth\n\n\
         - [x] **AUTH-001**: Users can log in.\n\
         - [x] **AUTH-002**: The system shall log in and shall log out.\n\
         - [x] **AUTH-003**: When asked, the system shall answer FAST. *(eval)*\n",
    );
    write(
        root,
        "tests/auth.rs",
        "// @spec AUTH-001, AUTH-002, AUTH-003\n",
    );
}

fn json_findings(root: &Path, extra: &[&str]) -> Vec<(String, String, u64)> {
    let mut args = vec!["--root", root.to_str().unwrap(), "--json", "check"];
    args.extend_from_slice(extra);
    let out = cli::run(&args);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut got: Vec<(String, String, u64)> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["check"].as_str().unwrap().to_owned(),
                f["message"].as_str().unwrap().to_owned(),
                f["location"]["line"].as_u64().unwrap_or(0),
            )
        })
        .collect();
    got.sort();
    got
}

fn opt_in_checks_of(findings: &[(String, String, u64)]) -> Vec<&str> {
    let mut v: Vec<&str> = findings
        .iter()
        .map(|f| f.0.as_str())
        .filter(|c| *c == "ears-lint" || *c == "code-coverage")
        .collect();
    v.dedup();
    v
}

// @spec CORE-020
#[test]
fn opt_in_checks_run_only_when_named() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    opt_in_project(root, "");
    assert_eq!(opt_in_checks_of(&json_findings(root, &[])), [] as [&str; 0]);
    let mcp = lid_conformance::norm::only(
        &Mcp::start().findings(root),
        &["ears-lint", "code-coverage"],
    );
    assert!(mcp.is_empty(), "{mcp:?}");

    assert_eq!(
        opt_in_checks_of(&json_findings(root, &["--only", "ears-lint,code-coverage"])),
        ["code-coverage", "ears-lint"]
    );

    let dir = tempfile::tempdir().unwrap();
    opt_in_project(dir.path(), "settings:\n  checks: [code-coverage]\n");
    assert_eq!(
        opt_in_checks_of(&json_findings(dir.path(), &[])),
        ["code-coverage"]
    );
}

// @spec CORE-025
#[test]
fn settings_enable_adds_opt_in_checks_to_the_default_set() {
    let dir = tempfile::tempdir().unwrap();
    opt_in_project(dir.path(), "settings:\n  enable: [ears-lint]\n");
    write(dir.path(), "src/ghost.rs", "// @spec AUTH-999\n");
    let all = json_findings(dir.path(), &[]);
    assert_eq!(opt_in_checks_of(&all), ["ears-lint"]);
    // The default checks still run alongside it.
    assert!(all.iter().any(|f| f.0 == "reverse-orphan"), "{all:?}");
    // An explicit request replaces the project's set, enable included.
    assert_eq!(
        opt_in_checks_of(&json_findings(dir.path(), &["--only", "coverage"])),
        [] as [&str; 0]
    );
}

// @spec CORE-021, CORE-022, CORE-023, CORE-024
#[test]
fn opt_in_checks_report_at_the_spec_line() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    opt_in_project(
        root,
        "settings:\n  checks: [ears-lint, code-coverage]\n  ears_lint:\n    imprecise_terms: [fast]\n",
    );
    let s = |c: &str, m: &str, l: u64| (c.to_owned(), m.to_owned(), l);
    assert_eq!(
        json_findings(root, &[]),
        [
            s(
                "code-coverage",
                "spec `AUTH-001` is marked [x] (implemented) but no code cites it",
                3
            ),
            s(
                "code-coverage",
                "spec `AUTH-002` is marked [x] (implemented) but no code cites it",
                4
            ),
            s(
                "code-coverage",
                "spec `AUTH-003` is marked [x] (implemented) but no code cites it",
                5
            ),
            s(
                "ears-lint",
                "spec `AUTH-001` is not in an EARS form (The … shall …; When/While/Where/If …, the … shall …)",
                3
            ),
            s(
                "ears-lint",
                "spec `AUTH-002` has 2 obligations (`shall` appears 2 times); split it into one spec each",
                4
            ),
            s(
                "ears-lint",
                "spec `AUTH-003` uses the imprecise term `fast`; say what it means measurably",
                5
            ),
        ]
    );

    // A code citation clears code-coverage; a test citation alone did not.
    write(
        root,
        "src/auth.rs",
        "// @spec AUTH-001, AUTH-002, AUTH-003\n",
    );
    assert!(
        json_findings(root, &[])
            .iter()
            .all(|f| f.0 != "code-coverage"),
    );
}

// ── Schema 1 projects ─────────────────────────────────────────────────

fn schema_1_project(root: &Path) {
    write(
        root,
        "docs/arrows/index.yaml",
        "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\nunmapped:\n  docs:\n    llds: [notes.md]\n",
    );
    write(
        root,
        "docs/arrows/auth.md",
        "# auth\n\n## References\n\n### LLD\n- docs/llds/auth.md (the design)\n\n### EARS\n- docs/specs/auth-specs.md (2 specs)\n",
    );
    // LID 1.1 already asked design docs for a decisions table.
    let lld = "# Design\n\n## Decisions & Alternatives\n\n| Decision | Chosen | Alternatives | Rationale |\n| --- | --- | --- | --- |\n| Store | Redis | Postgres | latency |\n";
    write(root, "docs/llds/auth.md", lld);
    write(root, "docs/llds/notes.md", lld);
    write(
        root,
        "docs/specs/auth-specs.md",
        "# auth\n\n- [x] **AUTH-001**: The system shall log in.\n- [ ] **AUTH-002**: The system shall log out.\n",
    );
    write(root, "tests/login.rs", "// @spec AUTH-001\n");
    write(root, "src/ghost.rs", "// @spec AUTH-404\n");
}

// @spec CORE-032
#[test]
fn a_schema_1_project_is_checked_like_a_schema_2_one_on_every_surface() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    schema_1_project(root);

    // The flat specs load: AUTH-001 is covered and only the ghost is an orphan.
    let expected = lid_conformance::norm::bag([(
        "reverse-orphan".to_owned(),
        "error".to_owned(),
        Some("src/ghost.rs".to_owned()),
        Some(1),
    )]);
    let cli = cli::findings(root);
    assert_eq!(cli, expected, "lidc");
    assert_eq!(Mcp::start().findings(root), expected, "lid-mcp");
    let lsp = lid_conformance::surfaces::lsp::findings(root).diagnostics;
    assert_eq!(
        lid_conformance::norm::without_lines(&lsp),
        lid_conformance::norm::without_lines(&expected),
        "lid-lsp"
    );
}

// @spec MCP-070
#[test]
fn scaffolding_tools_refuse_a_schema_1_project() {
    let dir = tempfile::tempdir().unwrap();
    schema_1_project(dir.path());
    let mut m = Mcp::start();
    let r = m.call(
        "lid_add_segment",
        &serde_json::json!({"project_root": dir.path(), "segment_id": "billing",
            "status": "MAPPED", "detail": "billing.md", "blocks": [], "children": []}),
    );
    assert!(r.failed(), "{}", r.text);
    assert!(r.text.contains("schema_version 2"), "{}", r.text);
    assert!(!dir.path().join("docs/intent").exists());
}

/// A schema-1 project whose `billing` spec file and LLD have bare names, as
/// LID 1.0 named them, and whose `pay` segment has neither.
fn schema_1_bare_names(root: &Path) {
    schema_1_project(root);
    write(
        root,
        "docs/arrows/index.yaml",
        "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n  billing:\n    status: MAPPED\n    detail: billing.md\n  pay:\n    status: MAPPED\n    detail: pay.md\nunmapped:\n  docs:\n    llds: [notes.md]\n",
    );
    write(
        root,
        "docs/arrows/billing.md",
        "# billing\n\n## References\n\n### LLD\n- docs/llds/billing.md\n\n### EARS\n- docs/specs/billing.md\n",
    );
    write(root, "docs/arrows/pay.md", "# pay\n\n## References\n");
    write(
        root,
        "docs/llds/billing.md",
        "# Billing design\n\n## Decisions & Alternatives\n\n| Decision | Chosen | Alternatives | Rationale |\n| --- | --- | --- | --- |\n| Ledger | append-only | mutable | audit |\n",
    );
    write(
        root,
        "docs/specs/billing.md",
        "# billing\n\n- [ ] **BILL-001**: The system shall invoice.\n",
    );
}

// @spec MCP-070
#[test]
fn add_spec_targets_the_flat_spec_file_of_a_schema_1_segment() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    schema_1_bare_names(root);
    let mut m = Mcp::start();

    let r = m.call(
        "lid_add_spec",
        &serde_json::json!({"project_root": root, "segment_id": "billing",
            "spec_id": "BILL-002", "text": "The system shall refund."}),
    );
    assert!(!r.failed(), "{}", r.text);
    assert!(
        std::fs::read_to_string(root.join("docs/specs/billing.md"))
            .unwrap()
            .contains("**BILL-002**"),
    );
    let listed = m.call(
        "lid_list_specs",
        &serde_json::json!({"project_root": root, "segment_id": "billing"}),
    );
    assert!(listed.text.contains("BILL-002"), "{}", listed.text);

    let r = m.call(
        "lid_add_spec",
        &serde_json::json!({"project_root": root, "segment_id": "pay",
            "spec_id": "PAY-001", "text": "The system shall pay."}),
    );
    assert!(r.failed(), "{}", r.text);
    assert!(r.text.contains("schema_version 2"), "{}", r.text);
    assert!(!root.join("docs/intent").exists());
}

// @spec MCP-070
#[test]
fn append_to_design_doc_appends_to_a_schema_1_lld() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    schema_1_bare_names(root);
    let mut m = Mcp::start();

    for seg in ["auth", "billing"] {
        let r = m.call(
            "lid_append_to_design_doc",
            &serde_json::json!({"project_root": root, "segment_id": seg,
                "content": "## Appended section"}),
        );
        assert!(!r.failed(), "{seg}: {}", r.text);
        assert!(
            std::fs::read_to_string(root.join(format!("docs/llds/{seg}.md")))
                .unwrap()
                .contains("## Appended section"),
            "{seg}"
        );
    }

    let r = m.call(
        "lid_append_to_design_doc",
        &serde_json::json!({"project_root": root, "segment_id": "pay",
            "content": "## Appended section"}),
    );
    assert!(r.failed(), "{}", r.text);
    assert!(r.text.contains("schema_version 2"), "{}", r.text);
    assert!(!root.join("docs/intent").exists());
}
