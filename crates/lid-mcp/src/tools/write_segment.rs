use lid_core::edit::{self, AddSegment, UpdateSegment};
use lid_core::model::{SegmentId, Status};
use rmcp::model::ErrorData;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::error::McpToolError;
use crate::registry::RepoRegistry;
use crate::tools::write_spec::{run_edit, write_result};

// ── lid_add_segment ───────────────────────────────────────────────────────────

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddSegmentInput {
    pub project_root: String,
    /// New segment ID (e.g. "auth").
    pub segment_id: String,
    /// Status string: "UNMAPPED", "MAPPED", etc.
    pub status: String,
    /// Path to the detail document, relative to `docs/arrows/`.
    pub detail: String,
    /// Segment IDs this segment blocks (optional).
    #[serde(default)]
    pub blocks: Vec<String>,
    /// Child segment IDs (optional).
    #[serde(default)]
    pub children: Vec<String>,
    /// Spec-ID prefix (e.g. "AUTH" for a top-level segment, "PEVAL-RUN" for a
    /// nested one). If omitted, derived from the path: parent segment name +
    /// segment name, uppercased and joined by a hyphen.
    #[serde(default)]
    pub spec_prefix: Option<String>,
    /// Parent segment ID when this is a child in a recursive design tree.
    #[serde(default)]
    pub parent: Option<String>,
}

pub async fn lid_add_segment(
    registry: &RepoRegistry,
    input: AddSegmentInput,
) -> Result<String, ErrorData> {
    let segment_id = parse_segment(&input.segment_id)?;
    let status = parse_status(&input.status)?;
    let blocks = parse_segments(&input.blocks)?;
    let children = parse_segments(&input.children)?;
    let parent = match &input.parent {
        Some(p) if !p.is_empty() => Some(parse_segment(p)?),
        _ => None,
    };

    let add = AddSegment {
        segment_id,
        status,
        detail: input.detail.clone(),
        blocks,
        children,
        spec_prefix: input.spec_prefix.clone(),
        parent,
    };
    let action = run_edit(registry, &input.project_root, move |repo| {
        edit::add_segment(repo, &add)
    })
    .await?;
    write_result(action, registry, &input.project_root).await
}

// ── lid_update_segment ────────────────────────────────────────────────────────

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateSegmentInput {
    pub project_root: String,
    pub segment_id: String,
    /// When present, update the status.
    #[serde(default)]
    pub status: Option<String>,
    /// When present, set or clear the `next` field (empty string → clear).
    #[serde(default)]
    pub next: Option<String>,
    /// When present, set or clear the `drift` field (empty string → clear).
    #[serde(default)]
    pub drift: Option<String>,
    /// When present, replace the `blocks` array (empty list → remove field).
    #[serde(default)]
    pub blocks: Option<Vec<String>>,
    /// When present, replace the `children` array (empty list → remove field)
    /// and set or clear each added or removed child's `parent` to match.
    #[serde(default)]
    pub children: Option<Vec<String>>,
    /// When present, set or clear the `parent` field (empty string → clear)
    /// and move the segment between the old and new parent's `children`.
    #[serde(default)]
    pub parent: Option<String>,
}

pub async fn lid_update_segment(
    registry: &RepoRegistry,
    input: UpdateSegmentInput,
) -> Result<String, ErrorData> {
    let segment_id = parse_segment(&input.segment_id)?;
    let blocks = input.blocks.as_deref().map(parse_segments).transpose()?;
    let children = input.children.as_deref().map(parse_segments).transpose()?;
    let status = input.status.as_deref().map(parse_status).transpose()?;

    let update = UpdateSegment {
        segment_id,
        status,
        next: input.next.clone(),
        drift: input.drift.clone(),
        blocks,
        children,
        parent: input.parent.clone(),
    };
    let action = run_edit(registry, &input.project_root, move |repo| {
        edit::update_segment(repo, &update)
    })
    .await?;
    write_result(action, registry, &input.project_root).await
}

// ── helpers ───────────────────────────────────────────────────────────────────

fn parse_segment(s: &str) -> Result<SegmentId, ErrorData> {
    SegmentId::parse(s)
        .map_err(|_| McpToolError::InvalidSegmentId(s.to_owned()))
        .map_err(ErrorData::from)
}

fn parse_segments(items: &[String]) -> Result<Vec<SegmentId>, ErrorData> {
    items.iter().map(|s| parse_segment(s)).collect()
}

fn parse_status(s: &str) -> Result<Status, ErrorData> {
    s.parse::<Status>()
        .map_err(|e| McpToolError::InvalidStatus(e.0))
        .map_err(ErrorData::from)
}
