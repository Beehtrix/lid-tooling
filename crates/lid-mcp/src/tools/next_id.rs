use rmcp::model::ErrorData;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::McpToolError;
use crate::registry::RepoRegistry;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct NextSpecIdInput {
    pub project_root: String,
    /// The segment to issue an ID for (e.g. "auth").
    pub segment_id: String,
}

#[derive(Debug, Serialize)]
struct NextSpecId {
    spec_id: String,
    file: String,
}

pub async fn lid_next_spec_id(
    registry: &RepoRegistry,
    input: NextSpecIdInput,
) -> Result<String, ErrorData> {
    let repo = registry
        .load(&input.project_root)
        .await
        .map_err(ErrorData::from)?;
    let (id, file) = repo
        .next_spec_id_for(&input.segment_id)
        .map_err(McpToolError::from)?;
    let out = NextSpecId {
        spec_id: id.to_string(),
        file: repo.display_path(&file.path),
    };
    serde_json::to_string_pretty(&out).map_err(|e| ErrorData::internal_error(e.to_string(), None))
}
