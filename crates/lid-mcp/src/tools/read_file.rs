use std::path::{Path, PathBuf};

use lid_core::model::SegmentId;
use rmcp::model::ErrorData;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::error::McpToolError;
use crate::registry::RepoRegistry;
use crate::tools::write_spec::WriteResult;

// ── lid_read_file ─────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReadFileInput {
    pub project_root: String,
    /// Path to the file, relative to the project root (the directory holding
    /// `docs/`, found from `project_root`), e.g.
    /// `"docs/intent/auth/auth-design.md"`. Absolute paths, `..`, hidden
    /// files and symlinks leading out of the project are refused.
    pub path: String,
}

pub async fn lid_read_file(
    registry: &RepoRegistry,
    input: ReadFileInput,
) -> Result<String, ErrorData> {
    let file_path = registry
        .resolve_file(&input.project_root, &input.path)
        .await
        .map_err(ErrorData::from)?;
    tokio::fs::read_to_string(&file_path)
        .await
        .map_err(McpToolError::Io)
        .map_err(ErrorData::from)
}

// ── lid_append_to_design_doc ──────────────────────────────────────────────────

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AppendToDesignDocInput {
    pub project_root: String,
    /// The segment whose design doc to append to (e.g. `"auth"`).
    pub segment_id: String,
    /// Markdown content to append, at the end of the doc. Start it with its
    /// own `## ` heading: without one it joins the doc's last section, which
    /// in a new doc is `## Decisions & Alternatives`. A blank line is
    /// inserted before the content when the file already exists.
    pub content: String,
}

pub async fn lid_append_to_design_doc(
    registry: &RepoRegistry,
    input: AppendToDesignDocInput,
) -> Result<String, ErrorData> {
    let seg = input.segment_id.to_lowercase();
    let id = SegmentId::parse(&seg)
        .map_err(|e| McpToolError::InvalidSegmentId(format!("'{seg}': {e}")))
        .map_err(ErrorData::from)?;

    // Append to the segment's existing design doc wherever it sits; only when
    // there is none, create it where the scaffold would, under its parent.
    let (root, design_path, shown): (PathBuf, PathBuf, String) = {
        let repo = registry
            .load(&input.project_root)
            .await
            .map_err(ErrorData::from)?;
        let path = match repo.segment_design_docs(&seg).as_slice() {
            [doc] => repo.root.join(&doc.path),
            [] if repo.layout() == lid_core::repo::Layout::Flat => {
                return Err(ErrorData::from(McpToolError::from(
                    lid_core::edit::EditError::NeedsSchema2("creating a design doc"),
                )));
            }
            [] => {
                let intent = repo.root.join("docs").join("intent");
                let dir = match repo.index.arrows.get(&id).and_then(|s| s.parent.as_ref()) {
                    Some(p) => intent.join(p.as_ref()).join(&seg),
                    None => intent.join(&seg),
                };
                dir.join(format!("{seg}-design.md"))
            }
            docs => {
                let mut paths: Vec<String> =
                    docs.iter().map(|d| repo.display_path(&d.path)).collect();
                paths.sort();
                return Err(ErrorData::from(McpToolError::InvalidInput(format!(
                    "segment '{seg}' has more than one design doc: {}",
                    paths.join(", ")
                ))));
            }
        };
        let shown = repo.display_path(&path);
        (repo.root.clone(), path, shown)
    };

    lid_core::edit::ensure_within(&root, &design_path)
        .map_err(McpToolError::Io)
        .map_err(ErrorData::from)?;
    if design_path.exists() {
        let mut existing = tokio::fs::read_to_string(&design_path)
            .await
            .map_err(McpToolError::Io)
            .map_err(ErrorData::from)?;
        if !existing.ends_with('\n') {
            existing.push('\n');
        }
        existing.push('\n');
        existing.push_str(&input.content);
        if !existing.ends_with('\n') {
            existing.push('\n');
        }
        atomic_write(&design_path, &existing)
            .await
            .map_err(ErrorData::from)?;
    } else {
        if let Some(parent) = design_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(McpToolError::Io)
                .map_err(ErrorData::from)?;
        }
        // The design doc `lidc init` scaffolds, so lld-decisions reads the
        // decisions table it expects.
        let header = format!(
            "# {seg} design\n\n## Overview\n\n<!-- Describe the design for {seg} here. -->\n\n\
             ## Decisions & Alternatives\n\n\
             | Decision | Chosen | Alternatives | Rationale |\n\
             | --- | --- | --- | --- |\n\n"
        );
        let body = format!("{}{}\n", header, input.content);
        atomic_write(&design_path, &body)
            .await
            .map_err(ErrorData::from)?;
    }

    let rediscover_error = registry.reload_error(Path::new(&input.project_root)).await;

    let out = WriteResult {
        action: format!("appended to {shown}"),
        warning: None,
        rediscover_error,
    };
    serde_json::to_string_pretty(&out).map_err(|e| ErrorData::internal_error(e.to_string(), None))
}

// ── helpers ───────────────────────────────────────────────────────────────────

async fn atomic_write(path: &Path, content: &str) -> Result<(), McpToolError> {
    let (path, content) = (path.to_owned(), content.to_owned());
    tokio::task::spawn_blocking(move || lid_core::edit::atomic_write(&path, &content))
        .await
        .map_err(|e| McpToolError::Io(std::io::Error::other(e)))?
        .map_err(McpToolError::Io)
}
