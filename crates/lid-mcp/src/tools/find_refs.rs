use rmcp::model::ErrorData;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use lid_core::SpecId;

use crate::error::McpToolError;
use crate::registry::RepoRegistry;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct FindRefsInput {
    pub project_root: String,
    /// The spec ID to find references for (e.g. "AUTH-UI-001").
    pub spec_id: String,
}

#[derive(Debug, Serialize)]
struct CitationEntry {
    file: String,
    line: usize,
    kind: String,
}

pub async fn lid_find_spec_references(
    registry: &RepoRegistry,
    input: FindRefsInput,
) -> Result<String, ErrorData> {
    let repo = registry
        .load(&input.project_root)
        .await
        .map_err(ErrorData::from)?;
    let id = SpecId::parse(&input.spec_id.to_uppercase())
        .map_err(|_| McpToolError::InvalidSpecId(input.spec_id.clone()))?;

    let refs: Vec<CitationEntry> = repo
        .references(std::slice::from_ref(&id))
        .into_iter()
        .map(|c| CitationEntry {
            file: repo.display_path(&c.file),
            line: c.line,
            kind: c.kind.to_string(),
        })
        .collect();

    serde_json::to_string_pretty(&refs).map_err(|e| ErrorData::internal_error(e.to_string(), None))
}
