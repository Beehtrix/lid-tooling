#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

use lid_mcp::{registry::RepoRegistry, tools};

#[tokio::test]
async fn init_creates_project_scaffold() {
    let dir = tempfile::tempdir().unwrap();

    let result = tools::init::lid_init(tools::init::InitInput {
        path: dir.path().to_string_lossy().into_owned(),
        segment: "core".to_owned(),
        spec_prefix: None,
    })
    .await
    .unwrap();

    let json: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert_eq!(json["segment"], "core");
    assert!(dir.path().join("docs/arrows/index.yaml").exists());
    assert!(dir.path().join("docs/arrows/core/overview.md").exists());
    assert!(dir.path().join("docs/intent/core/core-specs.md").exists());
    assert!(dir.path().join("docs/intent/core/core-design.md").exists());

    let index = fs::read_to_string(dir.path().join("docs/arrows/index.yaml")).unwrap();
    assert!(index.contains("schema_version: 2"));
    assert!(index.contains("core:"));

    assert_eq!(
        json["files_created"],
        serde_json::json!([
            "docs/arrows/index.yaml",
            "docs/arrows/core/overview.md",
            "docs/intent/core/core-specs.md",
            "docs/intent/core/core-design.md",
            "AGENTS.md",
            "CLAUDE.md"
        ])
    );
    assert_eq!(json["files_kept"], serde_json::json!([]));
}

#[tokio::test]
async fn init_then_discover_succeeds() {
    let dir = tempfile::tempdir().unwrap();

    tools::init::lid_init(tools::init::InitInput {
        path: dir.path().to_string_lossy().into_owned(),
        segment: "payments".to_owned(),
        spec_prefix: None,
    })
    .await
    .unwrap();

    let registry = RepoRegistry::new();
    let result = tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput {
            path: dir.path().to_string_lossy().into_owned(),
        },
    )
    .await
    .unwrap();

    let json: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert_eq!(json["segment_count"], 1);
    assert_eq!(json["schema_version"], 2);
}

#[tokio::test]
async fn init_rejects_existing_project() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("docs/arrows")).unwrap();
    fs::write(
        dir.path().join("docs/arrows/index.yaml"),
        "schema_version: 2\narrows: {}\n",
    )
    .unwrap();

    let result = tools::init::lid_init(tools::init::InitInput {
        path: dir.path().to_string_lossy().into_owned(),
        segment: "core".to_owned(),
        spec_prefix: None,
    })
    .await;

    assert!(result.is_err());
}

#[tokio::test]
async fn init_rejects_invalid_segment_name() {
    let dir = tempfile::tempdir().unwrap();

    let result = tools::init::lid_init(tools::init::InitInput {
        path: dir.path().to_string_lossy().into_owned(),
        segment: "My Segment".to_owned(),
        spec_prefix: None,
    })
    .await;

    assert!(result.is_err());
}

async fn init_core(dir: &Path) -> Result<serde_json::Value, rmcp::model::ErrorData> {
    tools::init::lid_init(tools::init::InitInput {
        path: dir.to_string_lossy().into_owned(),
        segment: "core".to_owned(),
        spec_prefix: None,
    })
    .await
    .map(|out| serde_json::from_str(&out).unwrap())
}

#[tokio::test]
async fn init_keeps_existing_arrow_doc() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("docs/arrows/core")).unwrap();
    fs::write(dir.path().join("docs/arrows/core/overview.md"), "# mine\n").unwrap();

    let json = init_core(dir.path()).await.unwrap();

    let index = fs::read_to_string(dir.path().join("docs/arrows/index.yaml")).unwrap();
    assert!(index.contains("core:"));
    for file in [
        "docs/intent/core/core-specs.md",
        "docs/intent/core/core-design.md",
        "AGENTS.md",
        "CLAUDE.md",
    ] {
        assert!(dir.path().join(file).exists(), "{file} missing");
    }
    assert_eq!(
        fs::read_to_string(dir.path().join("docs/arrows/core/overview.md")).unwrap(),
        "# mine\n"
    );
    assert_eq!(
        json["files_kept"],
        serde_json::json!(["docs/arrows/core/overview.md"])
    );
    assert_eq!(
        json["files_created"],
        serde_json::json!([
            "docs/arrows/index.yaml",
            "docs/intent/core/core-specs.md",
            "docs/intent/core/core-design.md",
            "AGENTS.md",
            "CLAUDE.md"
        ])
    );
}

#[tokio::test]
async fn init_reports_existing_intent_and_agents_as_kept() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("docs/intent/core")).unwrap();
    fs::write(
        dir.path().join("docs/intent/core/core-specs.md"),
        "my specs\n",
    )
    .unwrap();
    fs::write(dir.path().join("AGENTS.md"), "my agents\n").unwrap();

    let json = init_core(dir.path()).await.unwrap();

    assert_eq!(
        json["files_kept"],
        serde_json::json!(["docs/intent/core/core-specs.md", "AGENTS.md"])
    );
    assert_eq!(
        json["files_created"],
        serde_json::json!([
            "docs/arrows/index.yaml",
            "docs/arrows/core/overview.md",
            "docs/intent/core/core-design.md",
            "CLAUDE.md"
        ])
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("docs/intent/core/core-specs.md")).unwrap(),
        "my specs\n"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("AGENTS.md")).unwrap(),
        "my agents\n"
    );
}

#[tokio::test]
async fn init_leaves_no_index_when_a_step_fails() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("docs")).unwrap();
    fs::write(dir.path().join("docs/intent"), "not a directory").unwrap();

    assert!(init_core(dir.path()).await.is_err());
    assert!(!dir.path().join("docs/arrows/index.yaml").exists());

    fs::remove_file(dir.path().join("docs/intent")).unwrap();
    let json = init_core(dir.path()).await.unwrap();
    assert!(dir.path().join("docs/arrows/index.yaml").exists());
    assert!(dir.path().join("docs/intent/core/core-specs.md").exists());
    assert_eq!(
        json["files_kept"],
        serde_json::json!(["docs/arrows/core/overview.md"])
    );
}

fn make_repo(root: &Path) {
    fs::create_dir_all(root.join("docs/arrows")).unwrap();
    fs::create_dir_all(root.join("docs/intent/auth")).unwrap();
    fs::write(
        root.join("docs/arrows/index.yaml"),
        "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth/core.md\n",
    )
    .unwrap();
    fs::write(
        root.join("docs/intent/auth/auth-specs.md"),
        "- [ ] **AUTH-001**: the system shall authenticate users.\n- [x] **AUTH-002**: sessions shall expire.\n",
    )
    .unwrap();
}

#[tokio::test]
async fn discover_returns_root_and_segment_count() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());

    let registry = RepoRegistry::new();
    let result = tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput {
            path: dir.path().to_string_lossy().into_owned(),
        },
    )
    .await
    .unwrap();

    let json: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert_eq!(json["schema_version"], 2);
    assert_eq!(json["segment_count"], 1);
}

#[tokio::test]
async fn status_counts_specs() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());

    let registry = RepoRegistry::new();
    // register first
    tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput {
            path: dir.path().to_string_lossy().into_owned(),
        },
    )
    .await
    .unwrap();

    let result = tools::status::lid_status(
        &registry,
        tools::status::StatusInput {
            project_root: dir.path().to_string_lossy().into_owned(),
        },
    )
    .await
    .unwrap();

    let json: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert_eq!(json["open_specs"], 1);
    assert_eq!(json["implemented_specs"], 1);
    assert_eq!(json["total_specs"], 2);
}

#[tokio::test]
async fn update_spec_status_rewrites_file() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();

    let registry = RepoRegistry::new();
    tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput { path: root.clone() },
    )
    .await
    .unwrap();

    tools::write_spec::lid_update_spec_status(
        &registry,
        tools::write_spec::UpdateSpecStatusInput {
            project_root: root.clone(),
            spec_id: "AUTH-001".to_owned(),
            status: "implemented".to_owned(),
        },
    )
    .await
    .unwrap();

    let content = fs::read_to_string(dir.path().join("docs/intent/auth/auth-specs.md")).unwrap();
    assert!(content.contains("- [x] **AUTH-001**:"));
}

#[tokio::test]
async fn add_spec_appends_and_creates_file() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();

    let registry = RepoRegistry::new();
    tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput { path: root.clone() },
    )
    .await
    .unwrap();

    tools::write_spec::lid_add_spec(
        &registry,
        tools::write_spec::AddSpecInput {
            project_root: root.clone(),
            segment_id: "auth".to_owned(),
            spec_id: "AUTH-099".to_owned(),
            text: "passwords shall be hashed.".to_owned(),
            section: None,
        },
    )
    .await
    .unwrap();

    let content = fs::read_to_string(dir.path().join("docs/intent/auth/auth-specs.md")).unwrap();
    assert!(content.contains("- [ ] **AUTH-099**: passwords shall be hashed."));
}

#[tokio::test]
async fn add_segment_and_update_status() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();

    let registry = RepoRegistry::new();
    tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput { path: root.clone() },
    )
    .await
    .unwrap();

    tools::write_segment::lid_add_segment(
        &registry,
        tools::write_segment::AddSegmentInput {
            project_root: root.clone(),
            segment_id: "billing".to_owned(),
            status: "UNMAPPED".to_owned(),
            detail: "billing/core.md".to_owned(),
            blocks: vec![],
            children: vec![],
            spec_prefix: None,
            parent: None,
        },
    )
    .await
    .unwrap();

    tools::write_segment::lid_update_segment(
        &registry,
        tools::write_segment::UpdateSegmentInput {
            project_root: root.clone(),
            segment_id: "billing".to_owned(),
            status: Some("MAPPED".to_owned()),
            next: None,
            drift: None,
            blocks: None,
            children: None,
            parent: None,
        },
    )
    .await
    .unwrap();

    let content = fs::read_to_string(dir.path().join("docs/arrows/index.yaml")).unwrap();
    assert!(content.contains("billing:"));
    assert!(content.contains("MAPPED"));
}

// Realistic index.yaml fixture: dates, comments, inline arrays, taxonomy.
// Mirrors the structure of crates/lid-cli/tests/fixtures/urlshort/docs/arrows/index.yaml.
const REALISTIC_INDEX: &str = "\
schema_version: 2
last_updated: 2026-05-29

taxonomy:
  infrastructure: [storage, auth]
  domain: [shortener-core]

arrows:
  # ── Storage layer ────────────────────────────────────────────────────────────
  storage:
    status: MAPPED
    sampled: 2026-04-10
    audited: 2026-04-15
    detail: storage.md
    blocks: [shortener-core]
    children: [in-memory-store]
    next: \"provision Redis cluster; promote redis-store to MAPPED after infrastructure is ready\"

  in-memory-store:
    status: OK
    parent: storage
    audited: 2026-04-22
    detail: storage/in-memory-store.md

  # ── Domain layer ─────────────────────────────────────────────────────────────
  shortener-core:
    status: MAPPED
    sampled: 2026-04-20
    detail: shortener-core.md

  auth:
    status: UNMAPPED
    detail: auth.md
    blocks: [shortener-core]
    next: \"implement HMAC-SHA256 API-key middleware\"

unmapped:
  docs:
    intent: []
";

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn add_segment_does_not_reformat_realistic_yaml() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("docs/arrows")).unwrap();
    fs::create_dir_all(dir.path().join("docs/intent/auth")).unwrap();
    fs::write(dir.path().join("docs/arrows/index.yaml"), REALISTIC_INDEX).unwrap();
    fs::write(
        dir.path().join("docs/intent/auth/auth-specs.md"),
        "---\nprefix: USH-AUTH\n---\n- [ ] **USH-AUTH-001**: the system shall authenticate users.\n",
    )
    .unwrap();

    let root = dir.path().to_string_lossy().into_owned();
    let registry = RepoRegistry::new();
    tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput { path: root.clone() },
    )
    .await
    .unwrap();

    tools::write_segment::lid_add_segment(
        &registry,
        tools::write_segment::AddSegmentInput {
            project_root: root.clone(),
            segment_id: "billing".to_owned(),
            status: "UNMAPPED".to_owned(),
            detail: "billing/core.md".to_owned(),
            blocks: vec![],
            children: vec![],
            spec_prefix: Some("USH-BILL".to_owned()),
            parent: None,
        },
    )
    .await
    .unwrap();

    let after = fs::read_to_string(dir.path().join("docs/arrows/index.yaml")).unwrap();

    // New segment appears exactly once.
    assert_eq!(
        after.matches("billing:").count(),
        1,
        "segment header should appear once"
    );

    // No spurious fields injected by a full round-trip.
    assert!(
        !after.contains("blockedBy"),
        "blockedBy should not appear after add"
    );
    assert!(
        !after.contains("blocks: []"),
        "empty blocks should not be serialised"
    );
    assert!(
        !after.contains("children: []"),
        "empty children should not be serialised"
    );

    // Dates must remain as bare strings, not ISO timestamps.
    assert!(
        after.contains("sampled: 2026-04-10"),
        "sampled date must not be coerced"
    );
    assert!(
        after.contains("audited: 2026-04-15"),
        "audited date must not be coerced"
    );
    assert!(
        !after.contains("T00:00:00"),
        "dates must not become ISO timestamps"
    );

    // Comments must be preserved.
    assert!(
        after.contains("# ── Storage layer"),
        "section comments must be preserved"
    );
    assert!(
        after.contains("# ── Domain layer"),
        "section comments must be preserved"
    );

    // Inline arrays must stay inline.
    assert!(
        after.contains("blocks: [shortener-core]"),
        "inline arrays must stay inline after add"
    );
    assert!(
        after.contains("children: [in-memory-store]"),
        "inline arrays must stay inline after add"
    );
    assert!(
        after.contains("infrastructure: [storage, auth]"),
        "taxonomy inline arrays must stay inline"
    );

    // Every original line must still be present.
    for line in REALISTIC_INDEX.lines() {
        assert!(
            after.contains(line),
            "original line missing after add: {line:?}"
        );
    }

    // Scaffold files must be created.
    assert!(
        dir.path()
            .join("docs/intent/billing/billing-specs.md")
            .exists(),
        "specs.md must be created"
    );
    assert!(
        dir.path()
            .join("docs/intent/billing/billing-design.md")
            .exists(),
        "design.md must be created"
    );
    assert!(
        dir.path().join("docs/arrows/billing/core.md").exists(),
        "arrow doc must be created"
    );
}

#[tokio::test]
async fn read_file_returns_content() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let registry = RepoRegistry::new();

    let result = tools::read_file::lid_read_file(
        &registry,
        tools::read_file::ReadFileInput {
            project_root: root.clone(),
            path: "docs/intent/auth/auth-specs.md".to_owned(),
        },
    )
    .await
    .unwrap();

    assert!(result.contains("AUTH-001"));
}

#[tokio::test]
async fn read_file_rejects_path_traversal() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let registry = RepoRegistry::new();

    let result = tools::read_file::lid_read_file(
        &registry,
        tools::read_file::ReadFileInput {
            project_root: root.clone(),
            path: "../../etc/passwd".to_owned(),
        },
    )
    .await;

    assert!(result.is_err());
}

#[tokio::test]
async fn append_to_design_doc_creates_and_appends() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let registry = RepoRegistry::new();
    tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput { path: root.clone() },
    )
    .await
    .unwrap();

    // First call creates the file.
    tools::read_file::lid_append_to_design_doc(
        &registry,
        tools::read_file::AppendToDesignDocInput {
            project_root: root.clone(),
            segment_id: "auth".to_owned(),
            content: "## Decision\n\nUse HMAC-SHA256 for API key signing.".to_owned(),
        },
    )
    .await
    .unwrap();

    let content = fs::read_to_string(dir.path().join("docs/intent/auth/auth-design.md")).unwrap();
    assert!(content.contains("HMAC-SHA256"));
    assert!(content.contains("## Decision"));

    // Second call appends.
    tools::read_file::lid_append_to_design_doc(
        &registry,
        tools::read_file::AppendToDesignDocInput {
            project_root: root.clone(),
            segment_id: "auth".to_owned(),
            content: "## Open Questions\n\nToken rotation interval TBD.".to_owned(),
        },
    )
    .await
    .unwrap();

    let content2 = fs::read_to_string(dir.path().join("docs/intent/auth/auth-design.md")).unwrap();
    assert!(content2.contains("HMAC-SHA256"));
    assert!(content2.contains("Token rotation interval"));
}

#[tokio::test]
async fn update_spec_text_rewrites_text_preserves_status() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let registry = RepoRegistry::new();
    tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput { path: root.clone() },
    )
    .await
    .unwrap();

    tools::write_spec::lid_update_spec_text(
        &registry,
        tools::write_spec::UpdateSpecTextInput {
            project_root: root.clone(),
            spec_id: "AUTH-001".to_owned(),
            new_text: "the system SHALL authenticate users via HMAC-signed tokens.".to_owned(),
        },
    )
    .await
    .unwrap();

    let content = fs::read_to_string(dir.path().join("docs/intent/auth/auth-specs.md")).unwrap();
    assert!(content.contains(
        "- [ ] **AUTH-001**: the system SHALL authenticate users via HMAC-signed tokens."
    ));
    // AUTH-002 (implemented) must be untouched.
    assert!(content.contains("- [x] **AUTH-002**: sessions shall expire."));
}

#[tokio::test]
async fn update_segment_patches_blocks_without_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    // Use a realistic fixture to prove inline arrays and comments are preserved.
    fs::create_dir_all(dir.path().join("docs/arrows")).unwrap();
    fs::create_dir_all(dir.path().join("docs/intent/auth")).unwrap();
    fs::write(dir.path().join("docs/arrows/index.yaml"), REALISTIC_INDEX).unwrap();
    fs::write(
        dir.path().join("docs/intent/auth/auth-specs.md"),
        "---\nprefix: USH-AUTH\n---\n",
    )
    .unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let registry = RepoRegistry::new();
    tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput { path: root.clone() },
    )
    .await
    .unwrap();

    tools::write_segment::lid_update_segment(
        &registry,
        tools::write_segment::UpdateSegmentInput {
            project_root: root.clone(),
            segment_id: "auth".to_owned(),
            status: Some("MAPPED".to_owned()),
            next: None,
            drift: None,
            blocks: Some(vec!["shortener-core".to_owned(), "storage".to_owned()]),
            children: None,
            parent: None,
        },
    )
    .await
    .unwrap();

    let after = fs::read_to_string(dir.path().join("docs/arrows/index.yaml")).unwrap();

    // Status updated.
    assert!(
        after.contains("    status: MAPPED"),
        "status must be updated"
    );
    // Blocks updated.
    assert!(
        after.contains("blocks: [shortener-core, storage]"),
        "blocks must be updated"
    );
    // Dates and comments still intact.
    assert!(
        after.contains("sampled: 2026-04-10"),
        "dates must be preserved"
    );
    assert!(
        after.contains("# ── Storage layer"),
        "comments must be preserved"
    );
    // Other inline arrays untouched.
    assert!(
        after.contains("children: [in-memory-store]"),
        "other segment's arrays must be intact"
    );
}

#[tokio::test]
async fn add_child_segment_creates_files_in_parent_dir() {
    let dir = tempfile::tempdir().unwrap();
    // Build a minimal project with a parent segment already in the index.
    fs::create_dir_all(dir.path().join("docs/arrows")).unwrap();
    fs::create_dir_all(dir.path().join("docs/intent/payments")).unwrap();
    fs::write(
        dir.path().join("docs/arrows/index.yaml"),
        "schema_version: 2\narrows:\n  payments:\n    status: MAPPED\n    detail: payments/overview.md\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("docs/intent/payments/payments-specs.md"),
        "---\nprefix: PAY\n---\n\n# payments specs\n",
    )
    .unwrap();

    let root = dir.path().to_string_lossy().into_owned();
    let registry = RepoRegistry::new();
    tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput { path: root.clone() },
    )
    .await
    .unwrap();

    tools::write_segment::lid_add_segment(
        &registry,
        tools::write_segment::AddSegmentInput {
            project_root: root.clone(),
            segment_id: "checkout".to_owned(),
            status: "UNMAPPED".to_owned(),
            detail: "payments/checkout.md".to_owned(),
            blocks: vec![],
            children: vec![],
            spec_prefix: Some("PAY-CHECKOUT".to_owned()),
            parent: Some("payments".to_owned()),
        },
    )
    .await
    .unwrap();

    // Intent files must be under docs/intent/payments/checkout/, not docs/intent/checkout/.
    assert!(
        dir.path()
            .join("docs/intent/payments/checkout/checkout-specs.md")
            .exists(),
        "nested specs file should be created under parent dir"
    );
    assert!(
        dir.path()
            .join("docs/intent/payments/checkout/checkout-design.md")
            .exists(),
        "nested design file should be created under parent dir"
    );
    assert!(
        !dir.path().join("docs/intent/checkout").exists(),
        "flat top-level dir should not be created for child segment"
    );

    // Arrow doc references must point to the nested intent paths.
    let arrow_content =
        fs::read_to_string(dir.path().join("docs/arrows/payments/checkout.md")).unwrap();
    assert!(
        arrow_content.contains("docs/intent/payments/checkout/checkout-design.md"),
        "arrow doc LLD reference must use nested path"
    );

    // index.yaml must include parent field.
    let index = fs::read_to_string(dir.path().join("docs/arrows/index.yaml")).unwrap();
    assert!(
        index.contains("parent: payments"),
        "parent field must be written to index.yaml"
    );
}

#[tokio::test]
async fn add_spec_to_child_segment_finds_nested_path() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("docs/arrows")).unwrap();
    // Create a nested project: payments (parent) + checkout (child).
    fs::write(
        dir.path().join("docs/arrows/index.yaml"),
        "schema_version: 2\narrows:\n  payments:\n    status: MAPPED\n    detail: payments/overview.md\n  checkout:\n    status: MAPPED\n    parent: payments\n    detail: payments/checkout.md\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("docs/intent/payments/checkout")).unwrap();
    fs::write(
        dir.path()
            .join("docs/intent/payments/checkout/checkout-specs.md"),
        "---\nprefix: PAY-CHECKOUT\n---\n\n# checkout specs\n",
    )
    .unwrap();

    let root = dir.path().to_string_lossy().into_owned();
    let registry = RepoRegistry::new();
    tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput { path: root.clone() },
    )
    .await
    .unwrap();

    tools::write_spec::lid_add_spec(
        &registry,
        tools::write_spec::AddSpecInput {
            project_root: root.clone(),
            segment_id: "checkout".to_owned(),
            spec_id: "PAY-CHECKOUT-001".to_owned(),
            text: "The system shall complete checkout within 3 seconds.".to_owned(),
            section: None,
        },
    )
    .await
    .unwrap();

    let content = fs::read_to_string(
        dir.path()
            .join("docs/intent/payments/checkout/checkout-specs.md"),
    )
    .unwrap();
    assert!(
        content.contains("PAY-CHECKOUT-001"),
        "spec must be appended to the nested spec file"
    );
}

#[tokio::test]
async fn append_to_design_doc_leaves_a_same_named_tmp_file_alone() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let seg_dir = dir.path().join("docs/intent/auth");
    fs::write(seg_dir.join("auth-design.tmp"), "sentinel").unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let registry = RepoRegistry::new();
    tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput { path: root.clone() },
    )
    .await
    .unwrap();

    // The first call creates the doc, the second appends to it.
    for content in ["Use HMAC-SHA256.", "Token rotation TBD."] {
        tools::read_file::lid_append_to_design_doc(
            &registry,
            tools::read_file::AppendToDesignDocInput {
                project_root: root.clone(),
                segment_id: "auth".to_owned(),
                content: content.to_owned(),
            },
        )
        .await
        .unwrap();
    }

    let doc = fs::read_to_string(seg_dir.join("auth-design.md")).unwrap();
    assert!(doc.contains("HMAC-SHA256") && doc.contains("Token rotation"));
    assert_eq!(
        fs::read_to_string(seg_dir.join("auth-design.tmp")).unwrap(),
        "sentinel"
    );
    let mut names: Vec<String> = fs::read_dir(&seg_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["auth-design.md", "auth-design.tmp", "auth-specs.md"]
    );
}

#[tokio::test]
async fn append_to_design_doc_child_uses_parent_path() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("docs/arrows")).unwrap();
    fs::write(
        dir.path().join("docs/arrows/index.yaml"),
        "schema_version: 2\narrows:\n  payments:\n    status: MAPPED\n    detail: payments/overview.md\n  checkout:\n    status: MAPPED\n    parent: payments\n    detail: payments/checkout.md\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("docs/intent/payments/checkout")).unwrap();
    fs::write(
        dir.path()
            .join("docs/intent/payments/checkout/checkout-design.md"),
        "# checkout design\n\n## Overview\n\n<!-- stub -->\n",
    )
    .unwrap();

    let root = dir.path().to_string_lossy().into_owned();
    let registry = RepoRegistry::new();
    tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput { path: root.clone() },
    )
    .await
    .unwrap();

    tools::read_file::lid_append_to_design_doc(
        &registry,
        tools::read_file::AppendToDesignDocInput {
            project_root: root.clone(),
            segment_id: "checkout".to_owned(),
            content: "## Decision\n\nUse a single-page checkout flow.".to_owned(),
        },
    )
    .await
    .unwrap();

    let content = fs::read_to_string(
        dir.path()
            .join("docs/intent/payments/checkout/checkout-design.md"),
    )
    .unwrap();
    assert!(
        content.contains("## Decision"),
        "content must be appended to the nested design doc"
    );
    assert!(
        !dir.path()
            .join("docs/intent/checkout/checkout-design.md")
            .exists(),
        "must not create flat design doc for child segment"
    );
}

#[tokio::test]
async fn add_segment_derives_prefix_from_path_when_none_given() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();

    let registry = RepoRegistry::new();
    tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput { path: root.clone() },
    )
    .await
    .unwrap();

    tools::write_segment::lid_add_segment(
        &registry,
        tools::write_segment::AddSegmentInput {
            project_root: root.clone(),
            segment_id: "billing".to_owned(),
            status: "UNMAPPED".to_owned(),
            detail: "billing/core.md".to_owned(),
            blocks: vec![],
            children: vec![],
            spec_prefix: None,
            parent: None,
        },
    )
    .await
    .unwrap();

    let specs =
        fs::read_to_string(dir.path().join("docs/intent/billing/billing-specs.md")).unwrap();
    assert!(
        specs.contains("prefix: BILLING"),
        "top-level segment should get path-derived prefix BILLING, got: {specs}"
    );
}

#[tokio::test]
async fn add_nested_segment_derives_parent_prefix_from_path() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();

    let registry = RepoRegistry::new();
    tools::discover::lid_discover(
        &registry,
        tools::discover::DiscoverInput { path: root.clone() },
    )
    .await
    .unwrap();

    tools::write_segment::lid_add_segment(
        &registry,
        tools::write_segment::AddSegmentInput {
            project_root: root.clone(),
            segment_id: "tokens".to_owned(),
            status: "UNMAPPED".to_owned(),
            detail: "auth/tokens.md".to_owned(),
            blocks: vec![],
            children: vec![],
            spec_prefix: None,
            parent: Some("auth".to_owned()),
        },
    )
    .await
    .unwrap();

    let specs =
        fs::read_to_string(dir.path().join("docs/intent/auth/tokens/tokens-specs.md")).unwrap();
    assert!(
        specs.contains("prefix: AUTH-TOKENS"),
        "nested segment should get path-derived prefix AUTH-TOKENS, got: {specs}"
    );
}

fn write_index(root: &Path, arrows: &str) {
    fs::create_dir_all(root.join("docs/arrows")).unwrap();
    fs::write(
        root.join("docs/arrows/index.yaml"),
        format!("schema_version: 2\narrows:\n{arrows}"),
    )
    .unwrap();
}

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

async fn append_design(
    registry: &RepoRegistry,
    root: &Path,
    segment: &str,
) -> Result<serde_json::Value, rmcp::model::ErrorData> {
    tools::read_file::lid_append_to_design_doc(
        registry,
        tools::read_file::AppendToDesignDocInput {
            project_root: root.to_string_lossy().into_owned(),
            segment_id: segment.to_owned(),
            content: "## Appended\n\nNew text.".to_owned(),
        },
    )
    .await
    .map(|out| serde_json::from_str(&out).unwrap())
}

const DESIGN: &str = "# core design\n\n## Overview\n";

#[tokio::test]
async fn append_to_design_doc_follows_the_doc_after_a_reparent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_index(
        root,
        "  api:\n    status: MAPPED\n    detail: api/overview.md\n  core:\n    status: MAPPED\n    detail: core/overview.md\n",
    );
    write_file(root, "docs/intent/core/core-design.md", DESIGN);
    let registry = RepoRegistry::new();

    tools::write_segment::lid_update_segment(
        &registry,
        tools::write_segment::UpdateSegmentInput {
            project_root: root.to_string_lossy().into_owned(),
            segment_id: "core".to_owned(),
            status: None,
            next: None,
            drift: None,
            blocks: None,
            children: None,
            parent: Some("api".to_owned()),
        },
    )
    .await
    .unwrap();

    let json = append_design(&registry, root, "core").await.unwrap();

    assert!(!root.join("docs/intent/api/core").exists());
    let content = fs::read_to_string(root.join("docs/intent/core/core-design.md")).unwrap();
    assert!(content.contains("New text."), "{content}");
    let action = json["action"].as_str().unwrap();
    assert!(
        action.ends_with("docs/intent/core/core-design.md") && !action.contains("/api/"),
        "{action}"
    );
}

#[tokio::test]
async fn append_to_design_doc_finds_a_deeply_nested_doc() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_index(
        root,
        "  a:\n    status: MAPPED\n    detail: a/overview.md\n  b:\n    status: MAPPED\n    parent: a\n    detail: a/b.md\n  c:\n    status: MAPPED\n    parent: b\n    detail: a/c.md\n",
    );
    write_file(root, "docs/intent/a/b/c/c-design.md", "# c design\n");
    let registry = RepoRegistry::new();

    append_design(&registry, root, "c").await.unwrap();

    assert!(!root.join("docs/intent/b").exists());
    let content = fs::read_to_string(root.join("docs/intent/a/b/c/c-design.md")).unwrap();
    assert_eq!(content, "# c design\n\n## Appended\n\nNew text.\n");
}

#[tokio::test]
async fn append_to_design_doc_refuses_an_ambiguous_segment() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_index(
        root,
        "  core:\n    status: MAPPED\n    detail: core/overview.md\n",
    );
    write_file(root, "docs/intent/core/core-design.md", DESIGN);
    write_file(root, "docs/intent/x/core/core-design.md", DESIGN);
    let registry = RepoRegistry::new();

    let err = append_design(&registry, root, "core").await.unwrap_err();

    assert!(
        err.message.contains("docs/intent/core/core-design.md")
            && err.message.contains("docs/intent/x/core/core-design.md"),
        "{}",
        err.message
    );
    for rel in [
        "docs/intent/core/core-design.md",
        "docs/intent/x/core/core-design.md",
    ] {
        assert_eq!(fs::read_to_string(root.join(rel)).unwrap(), DESIGN);
    }
}

#[tokio::test]
async fn append_to_design_doc_rejects_an_invalid_segment_id() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_index(
        root,
        "  core:\n    status: MAPPED\n    detail: core/overview.md\n",
    );
    let registry = RepoRegistry::new();

    let err = append_design(&registry, root, "../evil").await.unwrap_err();

    assert!(err.message.contains("segment"), "{}", err.message);
    assert!(!root.join("docs/evil").exists());
}

/// Both file tools, called with `project_root` and `path`.
async fn read_with_both_tools(
    root: &str,
    path: &str,
) -> [Result<String, rmcp::model::ErrorData>; 2] {
    let registry = RepoRegistry::new();
    let read = tools::read_file::lid_read_file(
        &registry,
        tools::read_file::ReadFileInput {
            project_root: root.to_owned(),
            path: path.to_owned(),
        },
    )
    .await;
    let decision = tools::list_decisions::lid_get_decision(
        &registry,
        tools::list_decisions::GetDecisionInput {
            project_root: root.to_owned(),
            path: path.to_owned(),
        },
    )
    .await;
    [read, decision]
}

#[tokio::test]
async fn file_tools_reject_absolute_path_outside_project() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret.txt");
    std::fs::write(&secret, "TOP-SECRET").unwrap();
    for r in read_with_both_tools(&dir.path().to_string_lossy(), &secret.to_string_lossy()).await {
        assert!(
            r.is_err(),
            "absolute path outside the project was read: {r:?}"
        );
    }
}

#[tokio::test]
async fn file_tools_reject_absolute_path_inside_project() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let inside = dir.path().join("docs/intent/auth/auth-specs.md");
    for r in read_with_both_tools(&dir.path().to_string_lossy(), &inside.to_string_lossy()).await {
        assert!(
            r.is_err(),
            "paths must be relative to the project root: {r:?}"
        );
    }
}

#[tokio::test]
async fn file_tools_reject_a_root_that_is_not_a_lid_project() {
    let not_a_project = tempfile::tempdir().unwrap();
    std::fs::write(not_a_project.path().join("secret.txt"), "TOP-SECRET").unwrap();
    for r in read_with_both_tools(&not_a_project.path().to_string_lossy(), "secret.txt").await {
        assert!(
            r.is_err(),
            "read from a directory that is not a LID project: {r:?}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn file_tools_reject_symlink_leading_out_of_project() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "TOP-SECRET").unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("docs/decisions")).unwrap();
    for r in read_with_both_tools(&dir.path().to_string_lossy(), "docs/decisions/secret.txt").await
    {
        assert!(r.is_err(), "followed a symlink out of the project: {r:?}");
    }
}

#[tokio::test]
async fn file_tools_resolve_paths_against_the_discovered_root() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let sub = dir.path().join("docs/intent");
    for r in read_with_both_tools(&sub.to_string_lossy(), "docs/intent/auth/auth-specs.md").await {
        assert!(r.unwrap().contains("AUTH-001"));
    }
}

#[tokio::test]
async fn read_tools_refuse_dotdot_inside_project() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    // Resolves to an existing file inside the project, so only the '..' check refuses it.
    let path = "docs/../docs/intent/auth/auth-specs.md";
    for r in read_with_both_tools(&dir.path().to_string_lossy(), path).await {
        let err = r.expect_err("a path with '..' was read");
        assert!(err.message.contains("without '..'"), "{}", err.message);
    }
}

// @spec CORE-038
#[tokio::test]
async fn add_spec_accepts_what_next_spec_id_offers_and_not_a_foreign_prefix() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let specs = dir.path().join("docs/intent/auth/auth-specs.md");
    fs::write(&specs, "# auth specs\n").unwrap();
    let registry = RepoRegistry::new();
    let add = |id: &str| tools::write_spec::AddSpecInput {
        project_root: root.clone(),
        segment_id: "auth".to_owned(),
        spec_id: id.to_owned(),
        text: "The system shall do it.".to_owned(),
        section: None,
    };
    let err = tools::write_spec::lid_add_spec(&registry, add("QUUX-001"))
        .await
        .unwrap_err();
    assert!(err.message.contains("prefix AUTH"), "{}", err.message);
    assert_eq!(fs::read_to_string(&specs).unwrap(), "# auth specs\n");
    let next = next_auth_id(&registry, &root).await;
    tools::write_spec::lid_add_spec(&registry, add(&next))
        .await
        .unwrap();
}

async fn next_auth_id(registry: &RepoRegistry, root: &str) -> String {
    let out = tools::next_id::lid_next_spec_id(
        registry,
        tools::next_id::NextSpecIdInput {
            project_root: root.to_owned(),
            segment_id: "auth".to_owned(),
        },
    )
    .await
    .unwrap();
    serde_json::from_str::<serde_json::Value>(&out).unwrap()["spec_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

// @spec CORE-037
#[tokio::test]
async fn next_spec_id_respects_and_bumps_the_recorded_high_water_mark() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let specs = dir.path().join("docs/intent/auth/auth-specs.md");
    let text = std::fs::read_to_string(&specs).unwrap();
    let text = if text.starts_with("---\n") {
        text.replacen("---\n", "---\nnext: 40\n", 1)
    } else {
        format!("---\nnext: 40\n---\n{text}")
    };
    std::fs::write(&specs, text).unwrap();
    let registry = RepoRegistry::new();
    assert_eq!(next_auth_id(&registry, &root).await, "AUTH-040");
    tools::write_spec::lid_add_spec(
        &registry,
        tools::write_spec::AddSpecInput {
            project_root: root.clone(),
            segment_id: "auth".to_owned(),
            spec_id: "AUTH-040".to_owned(),
            text: "The system shall do forty.".to_owned(),
            section: None,
        },
    )
    .await
    .unwrap();
    assert!(
        std::fs::read_to_string(&specs)
            .unwrap()
            .contains("next: 41\n")
    );
    assert_eq!(next_auth_id(&registry, &root).await, "AUTH-041");
    let out: serde_json::Value = serde_json::from_str(
        &tools::write_spec::lid_add_spec(
            &registry,
            tools::write_spec::AddSpecInput {
                project_root: root.clone(),
                segment_id: "auth".to_owned(),
                spec_id: "AUTH-020".to_owned(),
                text: "The system shall fill a gap.".to_owned(),
                section: None,
            },
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let warning = out["warning"].as_str().unwrap();
    assert!(warning.contains("below the file's `next: 41`"), "{out}");
    assert!(
        std::fs::read_to_string(&specs)
            .unwrap()
            .contains("- [ ] **AUTH-020**: The system shall fill a gap.")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn file_tools_refuse_an_in_project_symlink_to_a_hidden_file() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    std::fs::write(dir.path().join(".env"), "API_KEY=TOP-SECRET").unwrap();
    std::fs::create_dir_all(dir.path().join("docs/decisions")).unwrap();
    std::os::unix::fs::symlink("../../.env", dir.path().join("docs/decisions/notes.md")).unwrap();
    for r in read_with_both_tools(&dir.path().to_string_lossy(), "docs/decisions/notes.md").await {
        assert!(r.is_err(), "read .env through an in-project symlink: {r:?}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn file_tools_refuse_a_directory_symlink_into_dot_git() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    std::fs::create_dir_all(dir.path().join(".git")).unwrap();
    std::fs::write(
        dir.path().join(".git/config"),
        "[remote]\n token = TOP-SECRET\n",
    )
    .unwrap();
    std::os::unix::fs::symlink("../.git", dir.path().join("docs/gitdir")).unwrap();
    for r in read_with_both_tools(&dir.path().to_string_lossy(), "docs/gitdir/config").await {
        assert!(
            r.is_err(),
            "read .git/config through a directory symlink: {r:?}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn append_through_a_design_doc_link_to_a_hidden_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    std::fs::write(dir.path().join(".env"), "API_KEY=TOP-SECRET\n").unwrap();
    std::os::unix::fs::symlink(
        "../../../.env",
        dir.path().join("docs/intent/auth/auth-design.md"),
    )
    .unwrap();
    let registry = RepoRegistry::new();
    let append = tools::read_file::lid_append_to_design_doc(
        &registry,
        tools::read_file::AppendToDesignDocInput {
            project_root: root.clone(),
            segment_id: "auth".to_owned(),
            content: "x".to_owned(),
        },
    )
    .await;
    assert!(append.is_err(), "append through a link to .env: {append:?}");
    for r in read_with_both_tools(&root, "docs/intent/auth/auth-design.md").await {
        assert!(
            !r.as_ref().is_ok_and(|s| s.contains("TOP-SECRET")),
            "read after append: {r:?}"
        );
    }
}

/// The specs file is a regular file when the project is discovered and is
/// swapped for a link to `.secret` before the write, so the edit reaches
/// `ensure_within` instead of being dropped by discovery's own filter.
#[cfg(unix)]
#[tokio::test]
async fn spec_edits_on_a_file_swapped_for_a_link_to_a_hidden_file_reveal_nothing() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let specs = dir.path().join("docs/intent/auth/more-specs.md");
    let body = "- [ ] **AUTH-009**: placeholder.\n";
    fs::write(&specs, body).unwrap();
    let repo = lid_core::LidRepo::discover(dir.path()).unwrap();

    fs::write(
        dir.path().join(".secret"),
        format!("{body}API_KEY=TOP-SECRET\n"),
    )
    .unwrap();
    fs::remove_file(&specs).unwrap();
    std::os::unix::fs::symlink("../../../.secret", &specs).unwrap();

    let id = lid_core::SpecId::parse("AUTH-009").unwrap();
    let err = lid_core::edit::set_spec_status(&repo, &id, lid_core::model::SpecStatus::Implemented)
        .unwrap_err();
    assert!(
        matches!(&err, lid_core::edit::EditError::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied),
        "{err:?}"
    );
    let update = tools::write_spec::lid_update_spec_text(
        &RepoRegistry::new(),
        tools::write_spec::UpdateSpecTextInput {
            project_root: root.clone(),
            spec_id: "AUTH-009".to_owned(),
            new_text: "changed".to_owned(),
        },
    )
    .await;
    assert!(update.is_err(), "{update:?}");
    assert!(
        fs::symlink_metadata(&specs)
            .unwrap()
            .file_type()
            .is_symlink(),
        "the link was replaced by a copy of .secret"
    );
    for r in read_with_both_tools(&root, "docs/intent/auth/more-specs.md").await {
        assert!(
            !r.as_ref().is_ok_and(|s| s.contains("TOP-SECRET")),
            "read after update: {r:?}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn init_keeps_dangling_claude_symlink() {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("notes.md", dir.path().join("CLAUDE.md")).unwrap();

    let json = init_core(dir.path()).await.unwrap();
    assert!(
        json["files_kept"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("CLAUDE.md"))
    );
    assert_eq!(
        fs::read_link(dir.path().join("CLAUDE.md")).unwrap(),
        Path::new("notes.md")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn init_does_not_write_through_a_dangling_agents_symlink() {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("elsewhere.md", dir.path().join("AGENTS.md")).unwrap();

    let json = init_core(dir.path()).await.unwrap();
    assert!(
        json["files_kept"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("AGENTS.md"))
    );
    assert!(!dir.path().join("elsewhere.md").exists());
}
