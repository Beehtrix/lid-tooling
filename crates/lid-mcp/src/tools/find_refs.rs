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

/// The spec's citations, and whether any spec file defines it, so an
/// undefined ID is not mistaken for one nothing cites.
#[derive(Debug, Serialize)]
struct References {
    id: String,
    defined: bool,
    citations: Vec<CitationEntry>,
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

    let citations: Vec<CitationEntry> = repo
        .references(std::slice::from_ref(&id))
        .into_iter()
        .map(|c| CitationEntry {
            file: repo.display_path(&c.file),
            line: c.line,
            kind: c.kind.to_string(),
        })
        .collect();

    let out = References {
        defined: repo.is_defined(&id),
        id: id.to_string(),
        citations,
    };
    serde_json::to_string_pretty(&out).map_err(|e| ErrorData::internal_error(e.to_string(), None))
}
