//! What each tool returns, field by field, on one fixture. cargo-mutants
//! showed whole tools could be replaced by `Ok("")` without the other suites
//! noticing; these pin their output.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::cast_possible_truncation
)]

use std::fs;
use std::path::Path;

use lid_mcp::server::LidMcpServer;
use rmcp::{
    RoleClient, ServiceExt,
    model::{CallToolRequestParams, CallToolResult},
    service::RunningService,
};
use serde_json::{Value, json};

async fn connect() -> RunningService<RoleClient, ()> {
    let (server_end, client_end) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let server = LidMcpServer::new().serve(server_end).await.unwrap();
        server.waiting().await.unwrap();
    });
    ().serve(client_end).await.unwrap()
}

/// The tool's result as JSON; panics when the call failed.
async fn ok(client: &RunningService<RoleClient, ()>, name: &'static str, args: Value) -> Value {
    let r = raw(client, name, args).await;
    assert_ne!(r.is_error, Some(true), "{name} failed: {r:?}");
    let text = r
        .content
        .first()
        .and_then(|c| c.as_text())
        .map(|t| t.text.clone())
        .unwrap();
    serde_json::from_str(&text).unwrap_or(Value::String(text))
}

async fn raw(
    client: &RunningService<RoleClient, ()>,
    name: &'static str,
    args: Value,
) -> CallToolResult {
    let Value::Object(arguments) = args else {
        panic!("object")
    };
    client
        .call_tool(CallToolRequestParams::new(name).with_arguments(arguments))
        .await
        .unwrap()
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// `auth` (two specs, one cited from a test and one from code) blocks
/// `billing`; a project decision and a node decision.
fn fixture(root: &Path) {
    write(
        root,
        "docs/arrows/index.yaml",
        "schema_version: 2\narrows:\n  auth:\n    status: OK\n    detail: auth/overview.md\n    blocks: [billing]\n    next: Add MFA\n  billing:\n    status: MAPPED\n    detail: billing/overview.md\n",
    );
    write(root, "docs/arrows/auth/overview.md", "# auth\n");
    write(root, "docs/arrows/billing/overview.md", "# billing\n");
    write(
        root,
        "docs/intent/auth/auth-specs.md",
        "---\nprefix: AUTH\n---\n\n# auth\n\n- [x] **AUTH-001**: The system shall log users in.\n- [ ] **AUTH-002**: The system shall expire sessions.\n- [D] **AUTH-003**: The system shall support passkeys.\n",
    );
    write(
        root,
        "docs/intent/billing/billing-specs.md",
        "# billing\n\n- [ ] **BILLING-001**: The system shall bill.\n",
    );
    write(root, "docs/intent/auth/auth-design.md", "# auth design\n");
    write(
        root,
        "docs/decisions/0001-storage.md",
        "# Store sessions in Redis\n",
    );
    write(
        root,
        "docs/intent/auth/decisions/tokens.md",
        "# Opaque tokens\n",
    );
    write(root, "tests/login.rs", "// @spec AUTH-001\n");
    write(root, "src/session.rs", "// @spec AUTH-002\n");
}

fn ids(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn read_tools_return_their_documented_fields() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;
    let p = || json!({"project_root": root});

    let status = ok(&c, "lid_status", p()).await;
    assert_eq!(
        (
            status["total_segments"].as_u64(),
            status["total_specs"].as_u64()
        ),
        (Some(2), Some(4)),
        "{status}"
    );
    assert_eq!(
        (
            status["implemented_specs"].as_u64(),
            status["open_specs"].as_u64(),
            status["deferred_specs"].as_u64()
        ),
        (Some(1), Some(2), Some(1)),
        "{status}"
    );

    let segs = ok(&c, "lid_list_segments", p()).await;
    assert_eq!(ids(&segs), ["auth", "billing"]);
    assert_eq!(segs[0]["blocks"], json!(["billing"]));
    // `blocked_by` is what index.yaml declares; it is not inferred from `blocks`.
    assert_eq!(segs[1]["blocked_by"], json!([]), "{segs}");
    assert_eq!(segs[0]["next"], "Add MFA");

    let auth = ok(
        &c,
        "lid_get_segment",
        json!({"project_root": root, "segment_id": "auth"}),
    )
    .await;
    assert_eq!(auth["status"], "OK");
    assert_eq!(ids(&auth["specs"]), ["AUTH-001", "AUTH-002", "AUTH-003"]);
    assert_eq!(auth["decision_docs"][0]["title"], "Opaque tokens", "{auth}");

    let specs = ok(
        &c,
        "lid_list_specs",
        json!({"project_root": root, "status": "open"}),
    )
    .await;
    assert_eq!(ids(&specs), ["AUTH-002", "BILLING-001"]);
    assert_eq!(specs[0]["line"], 8);
    assert_eq!(specs[0]["prefix"], "AUTH");
    assert!(specs[0]["text"].is_string(), "{specs}");

    let compact = ok(
        &c,
        "lid_list_specs",
        json!({"project_root": root, "status": "open", "include_text": false}),
    )
    .await;
    assert_eq!(ids(&compact), ["AUTH-002", "BILLING-001"]);
    assert!(compact[0].get("text").is_none(), "{compact}");
    assert_eq!(compact[0]["line"], 8);

    let bad = raw(
        &c,
        "lid_list_specs",
        json!({"project_root": root, "status": "done"}),
    )
    .await;
    assert_eq!(bad.is_error, Some(true), "{bad:?}");
    assert!(format!("{bad:?}").contains("done"), "{bad:?}");

    let refs = ok(
        &c,
        "lid_find_spec_references",
        json!({"project_root": root, "spec_id": "auth-001"}),
    )
    .await;
    assert_eq!(refs["id"], "AUTH-001");
    assert_eq!(refs["defined"], true);
    let citations = &refs["citations"];
    assert_eq!(citations.as_array().unwrap().len(), 1, "{refs}");
    assert_eq!(citations[0]["kind"], "test");
    assert_eq!(citations[0]["line"], 1);

    let hits = ok(
        &c,
        "lid_search",
        json!({"project_root": root, "query": "expire"}),
    )
    .await;
    let hit_ids: Vec<&str> = hits
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|h| h["id"].as_str())
        .collect();
    assert_eq!(hit_ids, ["AUTH-002"], "{hits}");
    let hits = ok(
        &c,
        "lid_search",
        json!({"project_root": root, "query": "bill"}),
    )
    .await;
    assert!(
        hits.as_array().unwrap().len() >= 2,
        "segment and spec match: {hits}"
    );

    let decisions = ok(&c, "lid_list_decisions", p()).await;
    assert_eq!(decisions.as_array().unwrap().len(), 2, "{decisions}");
    let project = ok(
        &c,
        "lid_list_decisions",
        json!({"project_root": root, "scope_filter": "project"}),
    )
    .await;
    assert_eq!(project.as_array().unwrap().len(), 1, "{project}");
    assert_eq!(project[0]["title"], "Store sessions in Redis");
    let node = ok(
        &c,
        "lid_list_decisions",
        json!({"project_root": root, "scope_filter": "node"}),
    )
    .await;
    assert_eq!(node[0]["title"], "Opaque tokens", "{node}");

    let doc = ok(
        &c,
        "lid_get_decision",
        json!({"project_root": root, "path": "docs/decisions/0001-storage.md"}),
    )
    .await;
    assert_eq!(doc, "# Store sessions in Redis\n");

    let next = ok(
        &c,
        "lid_next_spec_id",
        json!({"project_root": root, "segment_id": "auth"}),
    )
    .await;
    assert_eq!(next["spec_id"], "AUTH-004");
    let r = raw(
        &c,
        "lid_next_spec_id",
        json!({"project_root": root, "segment_id": "nope"}),
    )
    .await;
    assert_eq!(
        r.is_error,
        Some(true),
        "an unknown segment is a failure: {r:?}"
    );
}

#[tokio::test]
async fn check_counts_each_severity() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    // An orphan citation (error), and AUTH-002, open but cited from code
    // (spec-status-counts warning). BILLING-001 is open and uncited: no finding.
    write(
        dir.path(),
        "tests/ghost.rs",
        "// @spec AUTH-999\n// @spec AUTH-998\n",
    );
    // An unrecognised References subsection (arrow-doc-structure info).
    write(
        dir.path(),
        "docs/arrows/billing/overview.md",
        "# billing\n\n## References\n\n### Ears\n\n- docs/intent/billing/billing-specs.md\n",
    );
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;
    let v = ok(&c, "lid_check", json!({"project_root": root, "checks": ["reverse-orphan", "spec-status-counts", "arrow-doc-structure"]})).await;
    let count = |sev: &str| {
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["severity"] == sev)
            .count()
    };
    assert_eq!(v["errors"].as_u64().unwrap() as usize, count("error"));
    assert_eq!(v["warnings"].as_u64().unwrap() as usize, count("warning"));
    assert_eq!(v["infos"].as_u64().unwrap() as usize, count("info"));
    // Two errors and one warning, so a swapped severity filter shows.
    assert_eq!((count("error"), count("warning")), (2, 1), "{v}");
    assert_eq!(
        (v["errors"].as_u64(), v["warnings"].as_u64()),
        (Some(2), Some(1)),
        "{v}"
    );
    assert_eq!(count("info"), 1, "{v}");
    // total counts infos too, not only errors and warnings.
    assert_eq!(v["total"].as_u64(), Some(4), "{v}");
    assert_eq!(
        v["total"].as_u64().unwrap() as usize,
        v["findings"].as_array().unwrap().len()
    );
}

#[tokio::test]
async fn lid_check_rejects_unknown_check_ids() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;
    for checks in [json!(["nope"]), json!(["reverse-orphan", "nope"])] {
        let r = raw(
            &c,
            "lid_check",
            json!({"project_root": root, "checks": checks}),
        )
        .await;
        assert_eq!(r.is_error, Some(true), "{checks}: {r:?}");
        assert!(format!("{r:?}").contains("nope"), "{r:?}");
    }
}

#[tokio::test]
async fn lid_check_reports_discovered_root() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let sub = dir.path().join("docs/intent");
    let c = connect().await;
    let v = ok(
        &c,
        "lid_check",
        json!({"project_root": sub.to_string_lossy()}),
    )
    .await;
    let want = fs::canonicalize(dir.path()).unwrap();
    assert_eq!(
        v["root"].as_str(),
        Some(want.to_string_lossy().as_ref()),
        "{v}"
    );
}

#[tokio::test]
async fn writes_report_what_they_changed() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;
    let r = ok(&c, "lid_update_spec_text", json!({"project_root": root, "spec_id": "AUTH-002", "new_text": "The system shall expire idle sessions."})).await;
    assert!(r["action"].as_str().unwrap().contains("AUTH-002"), "{r}");
    assert!(r["rediscover_error"].is_null());
    let text = fs::read_to_string(dir.path().join("docs/intent/auth/auth-specs.md")).unwrap();
    assert!(
        text.contains("- [ ] **AUTH-002**: The system shall expire idle sessions."),
        "{text}"
    );
    // Only AUTH-002 changed.
    assert!(text.contains("- [x] **AUTH-001**: The system shall log users in."));

    // A spec in the second specs file: the lookup must pick the file that
    // defines it, not the first one.
    ok(&c, "lid_update_spec_text", json!({"project_root": root, "spec_id": "BILLING-001", "new_text": "The system shall bill monthly."})).await;
    let billing =
        fs::read_to_string(dir.path().join("docs/intent/billing/billing-specs.md")).unwrap();
    assert!(
        billing.contains("**BILLING-001**: The system shall bill monthly."),
        "{billing}"
    );

    let r = raw(
        &c,
        "lid_update_spec_text",
        json!({"project_root": root, "spec_id": "AUTH-404", "new_text": "x"}),
    )
    .await;
    assert_eq!(r.is_error, Some(true));

    let r = ok(&c, "lid_add_segment", json!({"project_root": root, "segment_id": "audit", "status": "MAPPED", "detail": "audit/overview.md", "blocks": [], "children": [], "spec_prefix": "AUD"})).await;
    assert!(r["action"].as_str().unwrap().contains("audit"), "{r}");
    let specs = fs::read_to_string(dir.path().join("docs/intent/audit/audit-specs.md")).unwrap();
    assert!(specs.contains("prefix: AUD"), "{specs}");
    let r = raw(&c, "lid_add_segment", json!({"project_root": root, "segment_id": "audit2", "status": "MAPPED", "detail": "audit2/overview.md", "blocks": [], "children": [], "spec_prefix": ""})).await;
    assert_ne!(
        r.is_error,
        Some(true),
        "an empty prefix falls back to the derived one: {r:?}"
    );
    let r = raw(&c, "lid_add_segment", json!({"project_root": root, "segment_id": "audit3", "status": "MAPPED", "detail": "audit3/overview.md", "blocks": [], "children": [], "parent": ""})).await;
    assert_ne!(r.is_error, Some(true), "an empty parent means none: {r:?}");
}

#[tokio::test]
async fn init_reports_its_files() {
    let dir = tempfile::tempdir().unwrap();
    let c = connect().await;
    let v = ok(&c, "lid_init", json!({"path": dir.path()})).await;
    assert_eq!(v["segment"], "core");
    let created: Vec<&str> = v["files_created"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap())
        .collect();
    assert!(created.contains(&"docs/arrows/index.yaml"), "{created:?}");
    for bad in ["Core", "2fa", "core-"] {
        let other = tempfile::tempdir().unwrap();
        let r = raw(
            &c,
            "lid_init",
            json!({"path": other.path(), "segment": bad}),
        )
        .await;
        assert_eq!(r.is_error, Some(true), "segment {bad} accepted");
        assert!(
            !other.path().join("docs").exists(),
            "segment {bad}: wrote files before refusing"
        );
    }
    for bad in ["auth", "AUTH-", "A--B"] {
        let other = tempfile::tempdir().unwrap();
        let r = raw(
            &c,
            "lid_init",
            json!({"path": other.path(), "spec_prefix": bad}),
        )
        .await;
        assert_eq!(r.is_error, Some(true), "prefix {bad} accepted");
        assert!(
            !other.path().join("docs").exists(),
            "prefix {bad}: wrote files before refusing"
        );
    }
    let other = tempfile::tempdir().unwrap();
    let r = raw(
        &c,
        "lid_init",
        json!({"path": other.path(), "segment": "a--b"}),
    )
    .await;
    assert_eq!(r.is_error, Some(true), "segment a--b accepted");
    let text = r.content.first().and_then(|c| c.as_text()).unwrap();
    assert!(
        text.text.contains("segment 'a--b'"),
        "the derived prefix is not traced to the segment: {}",
        text.text
    );
    assert!(!other.path().join("docs").exists());
}

#[tokio::test]
async fn impact_and_check_resources() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;
    let v = ok(
        &c,
        "lid_impact",
        json!({"project_root": root, "files": ["tests/login.rs", "nope.md"]}),
    )
    .await;
    assert_eq!(v["specs"], json!(["AUTH-001"]));
    assert_eq!(v["segments"], json!(["auth"]));
    assert_eq!(v["dependents"], json!(["billing"]));
    assert_eq!(v["unmapped"], json!(["nope.md"]));

    let list = c.list_all_resources().await.unwrap();
    assert_eq!(list.len(), lid_core::CheckId::ALL.len());
    let read = c
        .read_resource(rmcp::model::ReadResourceRequestParams::new(
            "lid://checks/coverage",
        ))
        .await
        .unwrap();
    let rmcp::model::ResourceContents::TextResourceContents { text, .. } = &read.contents[0] else {
        panic!("text expected")
    };
    assert!(text.starts_with("# `coverage`"), "{text}");
    assert!(text.contains("**Fix:**"), "{text}");
}

/// A schema-1 project whose `auth` and `billing` arrow docs both list one
/// specs file: `lid_impact` names both segments.
// @spec MCP-062
#[tokio::test]
async fn impact_in_a_schema_1_project_names_every_segment_listing_a_file() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "docs/arrows/index.yaml",
        "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n  billing:\n    status: MAPPED\n    detail: billing.md\n",
    );
    write(
        dir.path(),
        "docs/arrows/auth.md",
        "## References\n\n### EARS\n- `docs/specs/shared.md`\n",
    );
    write(
        dir.path(),
        "docs/arrows/billing.md",
        "## References\n\n### EARS\n- `docs/specs/shared.md`\n",
    );
    write(
        dir.path(),
        "docs/specs/shared.md",
        "# shared\n\n- [x] **SHARED-001**: The system shall share.\n",
    );
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;
    let v = ok(
        &c,
        "lid_impact",
        json!({"project_root": root, "files": ["docs/specs/shared.md"]}),
    )
    .await;
    assert_eq!(v["specs"], json!(["SHARED-001"]));
    assert_eq!(v["segments"], json!(["auth", "billing"]));
}

// @spec MCP-064
#[tokio::test]
async fn check_leaves_out_what_a_baseline_records() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    write(dir.path(), "tests/ghost.rs", "// @spec AUTH-999\n");
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;
    let checks = json!(["reverse-orphan"]);
    let all = ok(
        &c,
        "lid_check",
        json!({"project_root": root, "checks": checks}),
    )
    .await;
    assert_eq!(all["errors"], 1, "{all}");

    // A baseline recording that orphan, in the file format lidc writes.
    let repo = lid_core::LidRepo::discover(dir.path()).unwrap();
    let findings: Vec<_> = lid_core::checks::default_checks()
        .iter()
        .filter(|c| c.id() == lid_core::CheckId::ReverseOrphan)
        .flat_map(|c| c.run(&repo))
        .collect();
    let baseline = lid_core::baseline::Baseline::from_findings(&findings, &repo.root);
    write(
        dir.path(),
        "lid-baseline.json",
        &baseline.to_json().unwrap(),
    );
    write(dir.path(), "tests/ghost2.rs", "// @spec AUTH-998\n");

    let v = ok(
        &c,
        "lid_check",
        json!({"project_root": root, "checks": checks, "baseline": "lid-baseline.json"}),
    )
    .await;
    assert_eq!(v["errors"], 1, "{v}");
    assert_eq!(v["findings"][0]["spec"], "AUTH-998", "{v}");
    assert_eq!(v["baseline"]["baselined"], 1, "{v}");

    // An explicit baseline wins over settings.baseline, and "" turns it off.
    write(
        dir.path(),
        "empty-baseline.json",
        &lid_core::baseline::Baseline::from_findings(&[], &repo.root)
            .to_json()
            .unwrap(),
    );
    let index = dir.path().join("docs/arrows/index.yaml");
    let text = fs::read_to_string(&index).unwrap();
    fs::write(
        &index,
        format!("{text}settings:\n  baseline: empty-baseline.json\n"),
    )
    .unwrap();
    let v = ok(
        &c,
        "lid_check",
        json!({"project_root": root, "checks": checks, "baseline": "lid-baseline.json"}),
    )
    .await;
    assert_eq!(
        v["errors"], 1,
        "settings.baseline won over the argument: {v}"
    );
    fs::write(
        &index,
        format!("{text}settings:\n  baseline: lid-baseline.json\n"),
    )
    .unwrap();
    let v = ok(
        &c,
        "lid_check",
        json!({"project_root": root, "checks": checks}),
    )
    .await;
    assert_eq!(v["errors"], 1, "settings.baseline was not applied: {v}");
    let v = ok(
        &c,
        "lid_check",
        json!({"project_root": root, "checks": checks, "baseline": ""}),
    )
    .await;
    assert_eq!(v["errors"], 2, "an empty baseline did not turn it off: {v}");

    let r = raw(
        &c,
        "lid_check",
        json!({"project_root": root, "baseline": "../outside.json"}),
    )
    .await;
    assert_eq!(
        r.is_error,
        Some(true),
        "a baseline outside the root was read"
    );
}

// @spec MCP-065, MCP-066
#[tokio::test]
async fn fix_lists_marker_changes_and_writes_them_only_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    // AUTH-002 is open and cited from code: it looks implemented.
    let root = dir.path().to_string_lossy().into_owned();
    let specs = dir.path().join("docs/intent/auth/auth-specs.md");
    let before = fs::read_to_string(&specs).unwrap();
    let c = connect().await;

    // Without `checks`, every default check's fixes are listed.
    let v = ok(&c, "lid_fix", json!({"project_root": root})).await;
    assert!(
        v["fixes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["title"] == "Mark AUTH-002 implemented"),
        "{v}"
    );

    let v = ok(
        &c,
        "lid_fix",
        json!({"project_root": root, "checks": ["spec-status-counts"]}),
    )
    .await;
    assert_eq!(v["applied"], false, "{v}");
    assert_eq!(v["fixes"][0]["title"], "Mark AUTH-002 implemented", "{v}");
    assert_eq!(
        v["fixes"][0]["path"], "docs/intent/auth/auth-specs.md",
        "{v}"
    );
    assert_eq!(fs::read_to_string(&specs).unwrap(), before);

    let v = ok(
        &c,
        "lid_fix",
        json!({"project_root": root, "checks": ["spec-status-counts"], "apply": true}),
    )
    .await;
    assert_eq!(v["applied"], true, "{v}");
    let after = fs::read_to_string(&specs).unwrap();
    assert!(after.contains("- [x] **AUTH-002**"), "{after}");

    let r = raw(
        &c,
        "lid_fix",
        json!({"project_root": root, "checks": ["no-such-check"]}),
    )
    .await;
    assert_eq!(r.is_error, Some(true));
}

#[tokio::test]
async fn fix_checks_filter_limits_the_fixes() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let specs = dir.path().join("docs/intent/auth/auth-specs.md");
    let mut text = fs::read_to_string(&specs).unwrap();
    // Implemented and cited by nothing: a coverage fix.
    text.push_str("- [x] **AUTH-004**: The system shall audit logins.\n");
    fs::write(&specs, text).unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;

    let fixed = |v: &Value| -> Vec<String> {
        v["fixes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["spec"].as_str().unwrap().to_owned())
            .collect()
    };
    let v = ok(
        &c,
        "lid_fix",
        json!({"project_root": root, "checks": ["coverage"]}),
    )
    .await;
    assert_eq!(fixed(&v), ["AUTH-004"], "{v}");
    let v = ok(
        &c,
        "lid_fix",
        json!({"project_root": root, "checks": ["spec-status-counts"]}),
    )
    .await;
    assert_eq!(fixed(&v), ["AUTH-002"], "{v}");
}

// @spec MCP-075
#[cfg(unix)]
#[tokio::test]
async fn a_failed_fix_apply_names_the_fixes_already_written() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    write(
        dir.path(),
        "docs/intent/billing/billing-specs.md",
        "# billing\n\n- [ ] **BILLING-001**: The system shall bill.\n",
    );
    write(dir.path(), "tests/bill.rs", "// @spec BILLING-001\n");
    let billing = dir.path().join("docs/intent/billing");
    let mode = |m| fs::set_permissions(&billing, fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    if fs::write(billing.join(".probe"), "").is_ok() {
        // Running as root: the directory cannot be made unwritable.
        mode(0o755);
        return;
    }
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;

    let r = raw(
        &c,
        "lid_fix",
        json!({"project_root": root, "checks": ["spec-status-counts"], "apply": true}),
    )
    .await;
    mode(0o755);

    assert_eq!(r.is_error, Some(true), "{r:?}");
    let text = &r.content[0].as_text().unwrap().text;
    assert!(
        text.contains(
            "Mark BILLING-001 implemented at docs/intent/billing/billing-specs.md:3 failed after 1 of 2 fixes were written (Mark AUTH-002 implemented at docs/intent/auth/auth-specs.md:"
        ),
        "{text}"
    );
    let auth = fs::read_to_string(dir.path().join("docs/intent/auth/auth-specs.md")).unwrap();
    assert!(auth.contains("- [x] **AUTH-002**"), "{auth}");
}

// @spec MCP-069
#[tokio::test]
async fn stamp_records_hashes_that_lid_check_compares() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;

    let v = ok(&c, "lid_stamp", json!({"project_root": root})).await;
    assert_eq!(v["path"], "docs/arrows/stamps.yaml", "{v}");
    assert_eq!(v["stamped"][0]["id"], "AUTH-001", "{v}");
    assert_eq!(v["stamped"][0]["verdict"], "ok", "{v}");
    assert_eq!(v["stamped"][0]["hash"].as_str().unwrap().len(), 16, "{v}");
    assert_eq!(v["stamped"].as_array().unwrap().len(), 1, "{v}");
    assert!(v["rediscover_error"].is_null(), "{v}");

    let checks = json!({"project_root": root, "checks": ["staleness"]});
    let v = ok(&c, "lid_check", checks.clone()).await;
    assert_eq!(v["findings"].as_array().unwrap().len(), 0, "{v}");

    write(
        dir.path(),
        "tests/login.rs",
        "// @spec AUTH-001\nfn changed() {}\n",
    );
    let v = ok(&c, "lid_check", checks.clone()).await;
    assert_eq!(v["findings"][0]["check"], "staleness", "{v}");
    assert_eq!(v["findings"][0]["spec"], "AUTH-001", "{v}");

    let v = ok(
        &c,
        "lid_stamp",
        json!({"project_root": root, "ids": ["AUTH-001"], "verdict": "reviewed"}),
    )
    .await;
    assert_eq!(v["stamped"][0]["verdict"], "reviewed", "{v}");
    let v = ok(&c, "lid_check", checks).await;
    assert_eq!(v["findings"].as_array().unwrap().len(), 0, "{v}");

    for id in ["AUTH-002", "AUTH-999"] {
        let r = raw(&c, "lid_stamp", json!({"project_root": root, "ids": [id]})).await;
        assert_eq!(r.is_error, Some(true), "{id}");
    }
}

fn git(dir: &Path, args: &[&str]) -> bool {
    std::process::Command::new("git")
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
        // A throwaway fixture repo: ignore the developer's git config.
        // A config file that does not exist reads as empty on every OS.
        .env(
            "GIT_CONFIG_GLOBAL",
            std::env::temp_dir().join("lid-tooling-tests-no-gitconfig"),
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(args)
        .output()
        .is_ok_and(|o| o.status.success())
}

// @spec MCP-067
#[tokio::test]
async fn check_with_a_base_reports_lost_links() {
    let dir = tempfile::tempdir().unwrap();
    if !git(dir.path(), &["--version"]) {
        eprintln!("git is not on PATH; skipping");
        return;
    }
    fixture(dir.path());
    assert!(git(dir.path(), &["init", "-q"]));
    assert!(git(dir.path(), &["add", "-A"]));
    assert!(git(dir.path(), &["commit", "-q", "-m", "base"]));
    // AUTH-001 flips to [ ] and loses its only citation.
    write(
        dir.path(),
        "docs/intent/auth/auth-specs.md",
        "---\nprefix: AUTH\n---\n\n# auth\n\n- [ ] **AUTH-001**: The system shall log users in.\n- [ ] **AUTH-002**: The system shall expire sessions.\n- [D] **AUTH-003**: The system shall support passkeys.\n",
    );
    fs::remove_file(dir.path().join("tests/login.rs")).unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;

    let v = ok(
        &c,
        "lid_check",
        json!({"project_root": root, "checks": ["lost-links"], "base": "HEAD"}),
    )
    .await;
    assert_eq!(v["warnings"], 1, "{v}");
    let f = &v["findings"][0];
    assert_eq!(f["check"], "lost-links", "{v}");
    assert_eq!(f["spec"], "AUTH-001", "{v}");
    assert_eq!(
        f["message"],
        "spec `AUTH-001` was implemented and cited at HEAD; it is now [ ] and nothing cites it"
    );
    assert_eq!(f["location"]["line"], 7, "{v}");

    // Without base, nothing is compared.
    let v = ok(
        &c,
        "lid_check",
        json!({"project_root": root, "checks": ["lost-links"]}),
    )
    .await;
    assert_eq!(v["total"], 0, "{v}");

    let r = raw(
        &c,
        "lid_check",
        json!({"project_root": root, "base": "no-such-branch"}),
    )
    .await;
    assert_eq!(r.is_error, Some(true), "{r:?}");
    let text = r.content.first().and_then(|c| c.as_text()).unwrap();
    assert!(text.text.contains("unknown revision"), "{}", text.text);
}

// @spec MCP-071
#[tokio::test]
async fn check_uses_settings_base_unless_the_call_turns_it_off() {
    let dir = tempfile::tempdir().unwrap();
    if !git(dir.path(), &["--version"]) {
        eprintln!("git is not on PATH; skipping");
        return;
    }
    fixture(dir.path());
    assert!(git(dir.path(), &["init", "-q"]));
    assert!(git(dir.path(), &["add", "-A"]));
    assert!(git(dir.path(), &["commit", "-q", "-m", "base"]));
    fs::remove_file(dir.path().join("tests/login.rs")).unwrap();
    write(
        dir.path(),
        "docs/intent/auth/auth-specs.md",
        "---\nprefix: AUTH\n---\n\n# auth\n\n- [ ] **AUTH-001**: The system shall log users in.\n- [ ] **AUTH-002**: The system shall expire sessions.\n- [D] **AUTH-003**: The system shall support passkeys.\n",
    );
    let index = dir.path().join("docs/arrows/index.yaml");
    let text = fs::read_to_string(&index).unwrap() + "settings:\n  base: HEAD\n";
    fs::write(&index, text).unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;

    let v = ok(
        &c,
        "lid_check",
        json!({"project_root": root, "checks": ["lost-links"]}),
    )
    .await;
    assert_eq!(v["warnings"], 1, "{v}");
    assert_eq!(v["findings"][0]["spec"], "AUTH-001", "{v}");
    let v = ok(
        &c,
        "lid_check",
        json!({"project_root": root, "checks": ["lost-links"], "base": ""}),
    )
    .await;
    assert_eq!(v["total"], 0, "{v}");
}

// @spec MCP-068
#[tokio::test]
async fn check_with_results_reports_proven_coverage() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    write(
        dir.path(),
        "build/reports/junit.xml",
        r#"<testsuite><testcase name="login" file="tests/login.rs"><failure/></testcase></testsuite>"#,
    );
    write(
        dir.path(),
        "build/reports/pass.xml",
        r#"<testsuite><testcase name="login" file="tests/login.rs"/></testsuite>"#,
    );
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;

    let v = ok(
        &c,
        "lid_check",
        json!({"project_root": root, "checks": ["proven-coverage"], "results": ["build/**/*.xml"]}),
    )
    .await;
    assert_eq!(v["errors"], 1, "{v}");
    let f = &v["findings"][0];
    assert_eq!(f["check"], "proven-coverage", "{v}");
    assert_eq!(f["spec"], "AUTH-001", "{v}");
    assert_eq!(
        f["message"],
        "spec `AUTH-001`: a test in tests/login.rs fails (login; matched by file)"
    );
    assert_eq!(f["location"]["line"], 7, "{v}");

    // A plain path; the passing run proves AUTH-001.
    let v = ok(
        &c,
        "lid_check",
        json!({"project_root": root, "checks": ["proven-coverage"], "results": ["build/reports/pass.xml"]}),
    )
    .await;
    assert_eq!(v["total"], 0, "{v}");

    for bad in ["build/*.json", "../outside.xml", "/etc/hosts", ".git/x.xml"] {
        let r = raw(
            &c,
            "lid_check",
            json!({"project_root": root, "results": [bad]}),
        )
        .await;
        assert_eq!(r.is_error, Some(true), "{bad}: {r:?}");
    }
}

// @spec MCP-071
#[tokio::test]
async fn check_applies_settings_results_and_baseline_unless_the_call_says_otherwise() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    write(
        dir.path(),
        "build/junit.xml",
        r#"<testsuite><testcase name="login" file="tests/login.rs"><failure/></testcase></testsuite>"#,
    );
    let index = dir.path().join("docs/arrows/index.yaml");
    let text = fs::read_to_string(&index).unwrap()
        + "settings:\n  results: [build/*.xml]\n  base: no-such-branch\n  baseline: missing-baseline.json\n";
    fs::write(&index, text).unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;
    let checks_of = |v: &serde_json::Value| -> Vec<String> {
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["check"].as_str().unwrap().to_owned())
            .collect()
    };

    // The configured baseline does not exist: using it fails the call.
    let r = raw(&c, "lid_check", json!({"project_root": root, "base": ""})).await;
    assert_eq!(r.is_error, Some(true), "{r:?}");
    // "" turns it off; settings.results then adds a proven-coverage error.
    let v = ok(
        &c,
        "lid_check",
        json!({"project_root": root, "base": "", "baseline": ""}),
    )
    .await;
    assert!(checks_of(&v).contains(&"proven-coverage".to_owned()), "{v}");
    // A checks filter without proven-coverage or lost-links skips both
    // settings, so the bad base does not fail the call either.
    let v = ok(
        &c,
        "lid_check",
        json!({"project_root": root, "baseline": "", "checks": ["coverage"]}),
    )
    .await;
    assert!(
        !checks_of(&v).contains(&"proven-coverage".to_owned()),
        "{v}"
    );
}

fn error_text(r: &CallToolResult) -> String {
    assert_eq!(r.is_error, Some(true), "expected a failure: {r:?}");
    r.content
        .first()
        .and_then(|c| c.as_text())
        .map(|t| t.text.clone())
        .unwrap()
}

#[tokio::test]
async fn next_spec_id_names_a_segment_without_a_specs_file() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    write(
        dir.path(),
        "docs/arrows/index.yaml",
        "schema_version: 2\narrows:\n  auth:\n    status: OK\n    detail: auth/overview.md\n  billing:\n    status: MAPPED\n    detail: billing/overview.md\n  report:\n    status: MAPPED\n    detail: report/overview.md\n",
    );
    write(dir.path(), "docs/arrows/report/overview.md", "# report\n");
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;
    let r = raw(
        &c,
        "lid_next_spec_id",
        json!({"project_root": root, "segment_id": "report"}),
    )
    .await;
    let text = error_text(&r);
    assert!(text.contains("has no specs file"), "{text}");
    assert!(!text.contains("segment not found"), "{text}");
}

#[tokio::test]
async fn list_specs_selects_by_ids() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let c = connect().await;

    let specs = ok(
        &c,
        "lid_list_specs",
        json!({"project_root": root, "ids": ["auth-001"]}),
    )
    .await;
    assert_eq!(ids(&specs), ["AUTH-001"]);

    let specs = ok(
        &c,
        "lid_list_specs",
        json!({"project_root": root, "ids": ["AUTH-001", "BILLING-001"], "segment_id": "billing"}),
    )
    .await;
    assert_eq!(ids(&specs), ["BILLING-001"], "ids and segment intersect");

    let r = raw(
        &c,
        "lid_list_specs",
        json!({"project_root": root, "ids": ["AUTH-999"]}),
    )
    .await;
    let text = error_text(&r);
    assert!(text.contains("spec not found"), "{text}");

    let r = raw(
        &c,
        "lid_list_specs",
        json!({"project_root": root, "ids": ["bogus"]}),
    )
    .await;
    let text = error_text(&r);
    assert!(text.contains("invalid spec id"), "{text}");
}
