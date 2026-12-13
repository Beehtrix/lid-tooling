//! Every tool call reads the project as it is on disk, including edits made
//! outside the server (an agent's own file tools, an editor, `git checkout`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

use lid_mcp::{registry::RepoRegistry, tools};

const SPECS: &str = "docs/intent/auth/auth-specs.md";

fn make_repo(root: &Path) {
    fs::create_dir_all(root.join("docs/arrows")).unwrap();
    fs::create_dir_all(root.join("docs/intent/auth")).unwrap();
    fs::write(
        root.join("docs/arrows/index.yaml"),
        "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth/core.md\n",
    )
    .unwrap();
    fs::write(
        root.join(SPECS),
        "- [ ] **AUTH-001**: the system shall authenticate users.\n- [x] **AUTH-002**: sessions shall expire.\n",
    )
    .unwrap();
}

fn append(path: &Path, text: &str) {
    let mut content = fs::read_to_string(path).unwrap();
    content.push_str(text);
    fs::write(path, content).unwrap();
}

async fn status(registry: &RepoRegistry, root: &str) -> Result<serde_json::Value, String> {
    tools::status::lid_status(
        registry,
        tools::status::StatusInput {
            project_root: root.to_owned(),
        },
    )
    .await
    .map(|s| serde_json::from_str(&s).unwrap())
    .map_err(|e| e.message.to_string())
}

async fn check_ids(registry: &RepoRegistry, root: &str) -> Vec<String> {
    let out = tools::check::lid_check(
        registry,
        tools::check::CheckInput {
            project_root: root.to_owned(),
            checks: Vec::new(),
            baseline: None,
            base: None,
            results: None,
        },
    )
    .await
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["check"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn read_tools_see_edits_made_outside_the_server() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let registry = RepoRegistry::new();

    assert_eq!(status(&registry, &root).await.unwrap()["total_specs"], 2);

    append(
        &dir.path().join(SPECS),
        "- [ ] **AUTH-003**: passwords shall be hashed.\n",
    );

    let after = status(&registry, &root).await.unwrap();
    assert_eq!(after["total_specs"], 3);
    assert_eq!(after["open_specs"], 2);
}

#[tokio::test]
async fn check_sees_a_citation_added_outside_the_server() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let registry = RepoRegistry::new();

    assert!(
        !check_ids(&registry, &root)
            .await
            .contains(&"reverse-orphan".to_owned())
    );

    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/lib.rs"), "// @spec AUTH-999\n").unwrap();

    assert!(
        check_ids(&registry, &root)
            .await
            .contains(&"reverse-orphan".to_owned())
    );
}

#[tokio::test]
async fn discover_sees_a_segment_added_to_the_index_outside_the_server() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let registry = RepoRegistry::new();
    let discover = || {
        tools::discover::lid_discover(
            &registry,
            tools::discover::DiscoverInput { path: root.clone() },
        )
    };

    let before: serde_json::Value = serde_json::from_str(&discover().await.unwrap()).unwrap();
    assert_eq!(before["segment_count"], 1);

    append(
        &dir.path().join("docs/arrows/index.yaml"),
        "  billing:\n    status: UNMAPPED\n    detail: billing/core.md\n",
    );

    let after: serde_json::Value = serde_json::from_str(&discover().await.unwrap()).unwrap();
    assert_eq!(after["segment_count"], 2);
}

#[tokio::test]
async fn a_project_that_stops_loading_is_an_error_not_the_old_answer() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let registry = RepoRegistry::new();

    assert_eq!(status(&registry, &root).await.unwrap()["total_specs"], 2);

    fs::write(
        dir.path().join("docs/arrows/index.yaml"),
        "schema_version: 2\narrows: [not, a, map\n",
    )
    .unwrap();

    let err = status(&registry, &root).await.unwrap_err();
    assert!(err.contains("index.yaml"), "{err}");
}

#[tokio::test]
async fn reload_error_reports_a_project_that_no_longer_loads() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let registry = RepoRegistry::new();

    assert_eq!(registry.reload_error(dir.path()).await, None);

    fs::write(
        dir.path().join("docs/arrows/index.yaml"),
        "schema_version: 2\narrows: [not, a, map\n",
    )
    .unwrap();

    let err = registry.reload_error(dir.path()).await;
    assert!(
        err.as_deref().is_some_and(|e| e.contains("index.yaml")),
        "{err:?}"
    );
}

#[tokio::test]
async fn write_tools_find_a_spec_added_outside_the_server() {
    let dir = tempfile::tempdir().unwrap();
    make_repo(dir.path());
    let root = dir.path().to_string_lossy().into_owned();
    let registry = RepoRegistry::new();

    status(&registry, &root).await.unwrap();
    append(
        &dir.path().join(SPECS),
        "- [ ] **AUTH-003**: passwords shall be hashed.\n",
    );

    tools::write_spec::lid_update_spec_status(
        &registry,
        tools::write_spec::UpdateSpecStatusInput {
            project_root: root.clone(),
            spec_id: "AUTH-003".to_owned(),
            status: "implemented".to_owned(),
        },
    )
    .await
    .unwrap();

    let content = fs::read_to_string(dir.path().join(SPECS)).unwrap();
    assert!(content.contains("- [x] **AUTH-003**:"), "{content}");
}
