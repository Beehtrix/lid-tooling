use lid_core::SpecId;
use lid_core::model::spec::SpecStatus;
use lid_core::query::SpecQuery;
use rmcp::model::ErrorData;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::McpToolError;
use crate::registry::RepoRegistry;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListSpecsInput {
    pub project_root: String,
    /// Only the specs this segment owns: those in its `<segment>-specs.md`
    /// (e.g. "auth"). An unknown segment is an error.
    #[serde(default)]
    pub segment_id: Option<String>,
    /// Only specs with this status: "open", "implemented" or "deferred".
    #[serde(default)]
    pub status: Option<String>,
    /// Only IDs whose whole prefix is this (e.g. "TASK" matches TASK-001 but
    /// not TASK-TRACKER-001).
    #[serde(default)]
    pub prefix: Option<String>,
    /// Only these spec IDs. Each must be defined.
    #[serde(default)]
    pub ids: Vec<String>,
    /// Include each spec's text (default true). Set false for a compact list.
    #[serde(default)]
    pub include_text: Option<bool>,
}

#[derive(Debug, Serialize)]
struct SpecEntry {
    id: String,
    status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    file: String,
    line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    prefix: Option<String>,
}

pub async fn lid_list_specs(
    registry: &RepoRegistry,
    input: ListSpecsInput,
) -> Result<String, ErrorData> {
    let repo = registry
        .load(&input.project_root)
        .await
        .map_err(ErrorData::from)?;
    let status = input
        .status
        .as_deref()
        .map(str::parse::<SpecStatus>)
        .transpose()
        .map_err(|_| McpToolError::InvalidStatus(input.status.clone().unwrap_or_default()))?;
    let ids = input
        .ids
        .iter()
        .map(|i| {
            SpecId::parse(&i.to_uppercase()).map_err(|_| McpToolError::InvalidSpecId(i.clone()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let query = SpecQuery {
        segment: input.segment_id.clone(),
        prefix: input.prefix.as_deref().map(str::to_uppercase),
        status,
        ids,
    };
    let hits = repo.specs_matching(&query).map_err(McpToolError::from)?;
    let with_text = input.include_text.unwrap_or(true);

    let entries: Vec<SpecEntry> = hits
        .into_iter()
        .map(|h| SpecEntry {
            id: h.spec.id.to_string(),
            status: h.spec.status.to_string(),
            text: with_text.then(|| h.spec.text.clone()),
            file: repo.display_path(&h.file.path),
            line: h.spec.line,
            prefix: h.file.prefix.clone(),
        })
        .collect();

    serde_json::to_string_pretty(&entries)
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))
}
