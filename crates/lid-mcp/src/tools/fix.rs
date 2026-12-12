use std::collections::BTreeSet;
use std::path::Path;

use lid_core::CheckId;
use lid_core::fix;
use rmcp::model::ErrorData;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::McpToolError;
use crate::registry::RepoRegistry;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct FixInput {
    pub project_root: String,
    /// Only fix findings of these checks (kebab-case IDs, e.g. "coverage").
    /// When absent every fixable finding is considered. An unknown ID is an
    /// error.
    #[serde(default)]
    pub checks: Vec<String>,
    /// Write the fixes. When false (the default) they are only listed.
    #[serde(default)]
    pub apply: bool,
}

#[derive(Debug, Serialize)]
struct FixOutput {
    applied: bool,
    fixes: Vec<FixSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rediscover_error: Option<String>,
}

#[derive(Debug, Serialize)]
struct FixSummary {
    check: String,
    spec: String,
    path: String,
    line: usize,
    from: &'static str,
    to: &'static str,
    title: String,
}

pub async fn lid_fix(registry: &RepoRegistry, input: FixInput) -> Result<String, ErrorData> {
    let mut filter = BTreeSet::new();
    for raw in &input.checks {
        let id: CheckId = raw.parse().map_err(|e: String| {
            ErrorData::from(McpToolError::InvalidInput(format!("checks: {e}")))
        })?;
        filter.insert(id);
    }
    let repo = registry
        .load(&input.project_root)
        .await
        .map_err(ErrorData::from)?;
    let apply = input.apply;
    let planned = tokio::task::spawn_blocking(move || {
        let requested = (!filter.is_empty()).then_some(filter);
        let findings = lid_core::settings::run_checks(&repo, requested.as_ref());
        let planned = fix::fixes(&repo, &findings);
        if apply {
            fix::apply(&repo, &planned)?;
        }
        Ok::<_, Box<fix::ApplyError>>(planned)
    })
    .await
    .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
    let planned = match planned {
        Ok(planned) => planned,
        // Some fixes may be written: say which, and whether the project
        // still loads after them.
        Err(e) => {
            let mut message = e.to_string();
            if !e.written.is_empty()
                && let Some(re) = registry.reload_error(Path::new(&input.project_root)).await
            {
                message =
                    format!("{message}; after the written fixes the project does not load: {re}");
            }
            return Err(ErrorData::from(McpToolError::FixesPartlyWritten(message)));
        }
    };

    let rediscover_error = if apply && !planned.is_empty() {
        registry.reload_error(Path::new(&input.project_root)).await
    } else {
        None
    };
    let out = FixOutput {
        applied: apply,
        fixes: planned
            .iter()
            .map(|f| FixSummary {
                check: f.check.to_string(),
                spec: f.spec.to_string(),
                path: f.path_str(),
                line: f.line,
                from: fix::status_word(f.from),
                to: fix::status_word(f.to),
                title: f.title(),
            })
            .collect(),
        rediscover_error,
    };
    serde_json::to_string_pretty(&out).map_err(|e| ErrorData::internal_error(e.to_string(), None))
}
