use std::path::{Path, PathBuf};

use lid_core::scaffold;
use rmcp::model::ErrorData;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::McpToolError;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct InitInput {
    /// Absolute path to the directory where the LID project should be created.
    pub path: String,
    /// Name of the first segment (default: "core"). Lowercase letters, digits,
    /// and hyphens only.
    #[serde(default = "default_segment")]
    pub segment: String,
    /// Spec-ID prefix for the first segment (e.g. "MYAPP"). Defaults to the
    /// uppercased segment name.
    #[serde(default)]
    pub spec_prefix: Option<String>,
}

fn default_segment() -> String {
    "core".to_owned()
}

#[derive(Debug, Serialize)]
pub struct InitOutput {
    pub root: String,
    pub segment: String,
    pub files_created: Vec<String>,
    /// Scaffold files that already existed and were left untouched.
    pub files_kept: Vec<String>,
}

pub async fn lid_init(input: InitInput) -> Result<String, ErrorData> {
    let path = input.path.clone();
    let segment = input.segment.clone();
    let spec_prefix = input.spec_prefix.clone();
    tokio::task::spawn_blocking(move || init_blocking(&path, &segment, spec_prefix.as_deref()))
        .await
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?
        .map_err(ErrorData::from)
        .and_then(|out| {
            serde_json::to_string_pretty(&out)
                .map_err(|e| ErrorData::internal_error(e.to_string(), None))
        })
}

fn init_blocking(
    path: &str,
    segment: &str,
    explicit_prefix: Option<&str>,
) -> Result<InitOutput, McpToolError> {
    if !is_valid_segment(segment) {
        return Err(McpToolError::InvalidSegmentId(format!(
            "'{segment}': must be lowercase kebab-case, starting with a letter and not ending with '-'"
        )));
    }
    let derived;
    let spec_prefix = if let Some(p) = explicit_prefix {
        p
    } else {
        derived = segment.to_uppercase();
        derived.as_str()
    };
    if !lid_core::spec_ids::is_valid_prefix(spec_prefix) {
        let msg = if explicit_prefix.is_some() {
            format!(
                "spec prefix '{spec_prefix}' cannot start spec IDs: use upper-case groups such as AUTH or PAYMENT-GATEWAY"
            )
        } else {
            format!(
                "segment '{segment}' gives the spec prefix '{spec_prefix}', which cannot start spec IDs: pass spec_prefix, such as AUTH or PAYMENT-GATEWAY"
            )
        };
        return Err(McpToolError::InvalidInput(msg));
    }

    let root = std::fs::canonicalize(path)
        .or_else(|_| {
            std::fs::create_dir_all(path)?;
            std::fs::canonicalize(path)
        })
        .map_err(McpToolError::Io)?;

    let index_path = root.join("docs").join("arrows").join("index.yaml");
    if index_path.exists() {
        return Err(McpToolError::NotALidRepo(format!(
            "docs/arrows/index.yaml already exists at {}; project already initialized",
            root.display()
        )));
    }

    let segment_dir = root.join("docs").join("arrows").join(segment);
    for target in [&index_path, &segment_dir] {
        lid_core::edit::ensure_within(&root, target).map_err(McpToolError::Io)?;
    }
    std::fs::create_dir_all(&segment_dir).map_err(McpToolError::Io)?;

    let detail = format!("{segment}/overview.md");
    let arrow_path = root.join("docs").join("arrows").join(&detail);
    let intent_dir = root.join("docs").join("intent").join(segment);
    let expected = [
        arrow_path,
        intent_dir.join(format!("{segment}-specs.md")),
        intent_dir.join(format!("{segment}-design.md")),
        root.join("AGENTS.md"),
        root.join("CLAUDE.md"),
    ];

    // index.yaml is written last: every step before it skips existing files,
    // so a failed init can simply be retried.
    let mut written: Vec<PathBuf> = scaffold::scaffold_arrow_doc(&root, &detail, segment, None)
        .map_err(McpToolError::Io)?
        .into_iter()
        .collect();
    written.extend(
        scaffold::scaffold_intent_dir(&root, None, segment, spec_prefix)
            .map_err(McpToolError::Io)?,
    );
    written.extend(scaffold::scaffold_instruction_files(&root).map_err(McpToolError::Io)?);

    let index_yaml = format!(
        "schema_version: 2\narrows:\n  {segment}:\n    status: UNMAPPED\n    detail: {detail}\n"
    );
    std::fs::write(&index_path, &index_yaml).map_err(McpToolError::Io)?;

    let rel = |p: &Path| {
        p.strip_prefix(&root)
            .unwrap_or(p)
            .to_string_lossy()
            .into_owned()
    };

    let mut files_created = vec![rel(&index_path)];
    let mut files_kept = Vec::new();
    for path in &expected {
        if written.contains(path) {
            files_created.push(rel(path));
        } else {
            files_kept.push(rel(path));
        }
    }

    Ok(InitOutput {
        root: root.to_string_lossy().into_owned(),
        segment: segment.to_owned(),
        files_created,
        files_kept,
    })
}

/// The segment-ID grammar of `index.yaml` (`SegmentId::parse`): a scaffold
/// with any other ID would not load.
fn is_valid_segment(s: &str) -> bool {
    lid_core::SegmentId::parse(s).is_ok()
}
