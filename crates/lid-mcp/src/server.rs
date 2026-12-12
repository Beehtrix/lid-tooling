use std::sync::Arc;

use rmcp::{
    RoleServer, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{
        AnnotateAble, Implementation, ListResourcesResult, PaginatedRequestParams, RawResource,
        ReadResourceRequestParams, ReadResourceResult, ResourceContents, ServerCapabilities,
        ServerInfo,
    },
    service::RequestContext,
    tool, tool_handler, tool_router,
};

use crate::registry::RepoRegistry;
use crate::tools::{
    check::CheckInput,
    discover::DiscoverInput,
    find_refs::FindRefsInput,
    fix::FixInput,
    get_segment::GetSegmentInput,
    impact::ImpactInput,
    init::InitInput,
    list_decisions::{GetDecisionInput, ListDecisionsInput},
    list_segments::ListSegmentsInput,
    list_specs::ListSpecsInput,
    next_id::NextSpecIdInput,
    read_file::{AppendToDesignDocInput, ReadFileInput},
    search::SearchInput,
    stamp::StampInput,
    status::StatusInput,
    write_segment::{AddSegmentInput, UpdateSegmentInput},
    write_spec::{AddSpecInput, UpdateSpecStatusInput, UpdateSpecTextInput},
};

#[derive(Clone)]
pub struct LidMcpServer {
    registry: Arc<RepoRegistry>,
    /// Read by the methods `#[tool_handler]` generates on `ServerHandler`.
    tool_router: ToolRouter<Self>,
}

impl Default for LidMcpServer {
    fn default() -> Self {
        Self::new()
    }
}

impl LidMcpServer {
    #[must_use]
    pub fn new() -> Self {
        Self {
            registry: Arc::new(RepoRegistry::new()),
            tool_router: Self::tool_router(),
        }
    }
}

#[tool_router]
impl LidMcpServer {
    #[tool(
        description = "Scaffold a new LID project at `path`. Creates docs/arrows/index.yaml (schema v2), a stub arrow document, docs/intent/, AGENTS.md and CLAUDE.md. Accepts an optional `segment` name (default: \"core\"). Fails if docs/arrows/index.yaml already exists there; any other scaffold file that already exists is kept. Returns the canonical root, `files_created`, and `files_kept`."
    )]
    async fn lid_init(&self, Parameters(input): Parameters<InitInput>) -> Result<String, String> {
        crate::tools::init::lid_init(input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Find the LID project at or above `path` and return its canonical root, schema version and segment count. Use the returned root as `project_root` for the other tools."
    )]
    async fn lid_discover(
        &self,
        Parameters(input): Parameters<DiscoverInput>,
    ) -> Result<String, String> {
        crate::tools::discover::lid_discover(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Return an overview of a LID project: segments (with statuses) and spec counts (open / implemented / deferred)."
    )]
    async fn lid_status(
        &self,
        Parameters(input): Parameters<StatusInput>,
    ) -> Result<String, String> {
        crate::tools::status::lid_status(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Return the next free spec ID for a segment and the specs file it belongs in: one past the highest number of the file's prefix used anywhere in the project, and never below the file's `next:` frontmatter, so a deleted ID is not offered again. Use it before lid_add_spec."
    )]
    async fn lid_next_spec_id(
        &self,
        Parameters(input): Parameters<NextSpecIdInput>,
    ) -> Result<String, String> {
        crate::tools::next_id::lid_next_spec_id(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Map changed files to what they touch: the spec IDs each file cites or defines, the segments of those specs and of any specs file, design doc or arrow doc given, and the segments that depend on them through `blocks`, `children` and `blockedBy` (one hop, or every hop with `transitive`). Files that map to nothing are listed under `unmapped`. Paths are root-relative or absolute."
    )]
    async fn lid_impact(
        &self,
        Parameters(input): Parameters<ImpactInput>,
    ) -> Result<String, String> {
        crate::tools::impact::lid_impact(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Record that implemented specs were reviewed against the tests citing them: write a hash of each spec's text and of its citing test blocks, with a verdict (default \"ok\"), to docs/arrows/stamps.yaml, keeping other entries. Without `ids` every implemented spec a test cites is stamped. The `staleness` check warns when a stamped spec or its tests change. Returns `{path, stamped: [{id, hash, verdict}], rediscover_error}`."
    )]
    async fn lid_stamp(&self, Parameters(input): Parameters<StampInput>) -> Result<String, String> {
        crate::tools::stamp::lid_stamp(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "List, or with `apply: true` write, the spec-marker fixes for current findings, as lid-lsp offers them as quick fixes: an open or deferred spec cited from code or tests is marked implemented, and an implemented spec nothing cites is marked open. Optionally limit to some check IDs. Without `apply` nothing is changed."
    )]
    async fn lid_fix(&self, Parameters(input): Parameters<FixInput>) -> Result<String, String> {
        crate::tools::fix::lid_fix(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Run coherence checks on a LID project and return all findings. Optionally filter to specific check IDs, and pass a `baseline` file (as `lidc check --write-baseline` writes it) to get only the findings it does not record."
    )]
    async fn lid_check(&self, Parameters(input): Parameters<CheckInput>) -> Result<String, String> {
        crate::tools::check::lid_check(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "List all segments in the project's arrow index, including status, blocks, and detail path."
    )]
    async fn lid_list_segments(
        &self,
        Parameters(input): Parameters<ListSegmentsInput>,
    ) -> Result<String, String> {
        crate::tools::list_segments::lid_list_segments(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Get full details for one segment, including all its associated spec lines."
    )]
    async fn lid_get_segment(
        &self,
        Parameters(input): Parameters<GetSegmentInput>,
    ) -> Result<String, String> {
        crate::tools::get_segment::lid_get_segment(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "List the spec lines in the project, with file, line, status and text. Optionally filter by owning segment, status, ID prefix or a list of IDs; set `include_text` to false for a compact list. A segment with no specs file is an error, not an empty list."
    )]
    async fn lid_list_specs(
        &self,
        Parameters(input): Parameters<ListSpecsInput>,
    ) -> Result<String, String> {
        crate::tools::list_specs::lid_list_specs(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Find all source-code locations that cite a spec ID via `@spec SPEC-ID` or a `spec_ids` entry in a JSON file. Returns `{id, defined, citations}`; `defined` is false when no spec file defines the ID, so a typo is not mistaken for a spec nothing cites."
    )]
    async fn lid_find_spec_references(
        &self,
        Parameters(input): Parameters<FindRefsInput>,
    ) -> Result<String, String> {
        crate::tools::find_refs::lid_find_spec_references(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Case-insensitive substring search across segment IDs, spec IDs, and spec text."
    )]
    async fn lid_search(
        &self,
        Parameters(input): Parameters<SearchInput>,
    ) -> Result<String, String> {
        crate::tools::search::lid_search(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Add a new segment to the project's arrow index. Fails if the segment already exists."
    )]
    async fn lid_add_segment(
        &self,
        Parameters(input): Parameters<AddSegmentInput>,
    ) -> Result<String, String> {
        crate::tools::write_segment::lid_add_segment(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Update fields on an existing segment (status, next, drift). Omit fields that should not change."
    )]
    async fn lid_update_segment(
        &self,
        Parameters(input): Parameters<UpdateSegmentInput>,
    ) -> Result<String, String> {
        crate::tools::write_segment::lid_update_segment(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Update the status marker on a spec line (open / implemented / deferred). Atomically rewrites the spec file."
    )]
    async fn lid_update_spec_status(
        &self,
        Parameters(input): Parameters<UpdateSpecStatusInput>,
    ) -> Result<String, String> {
        crate::tools::write_spec::lid_update_spec_status(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Append a new open spec line to a segment's spec file. Creates the file (with a header) if it does not exist. Fails if the spec ID already exists. An ID below the file's `next:` high-water mark is added with a `warning` in the result, since it may be a deleted spec's ID."
    )]
    async fn lid_add_spec(
        &self,
        Parameters(input): Parameters<AddSpecInput>,
    ) -> Result<String, String> {
        crate::tools::write_spec::lid_add_spec(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Update the requirement text of an existing spec line, preserving its status marker and ID."
    )]
    async fn lid_update_spec_text(
        &self,
        Parameters(input): Parameters<UpdateSpecTextInput>,
    ) -> Result<String, String> {
        crate::tools::write_spec::lid_update_spec_text(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Read the full content of a file within the LID project (e.g. a design doc, arrow doc, or spec file). Path is relative to the project root (found from project_root); absolute paths, '..', hidden files and symlinks leading out of the project are refused."
    )]
    async fn lid_read_file(
        &self,
        Parameters(input): Parameters<ReadFileInput>,
    ) -> Result<String, String> {
        crate::tools::read_file::lid_read_file(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "List all standalone decision documents in the project. Returns path, scope (project or node with segment name), and title. Optionally filter by scope_filter: \"project\" or \"node\"."
    )]
    async fn lid_list_decisions(
        &self,
        Parameters(input): Parameters<ListDecisionsInput>,
    ) -> Result<String, String> {
        crate::tools::list_decisions::lid_list_decisions(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Read the full markdown content of a standalone decision document. Path is relative to the project root (found from project_root), e.g. \"docs/decisions/arch.md\" or \"docs/intent/auth/decisions/token.md\"; absolute paths, '..', hidden files and symlinks leading out of the project are refused."
    )]
    async fn lid_get_decision(
        &self,
        Parameters(input): Parameters<GetDecisionInput>,
    ) -> Result<String, String> {
        crate::tools::list_decisions::lid_get_decision(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }

    #[tool(
        description = "Append markdown content to the segment's existing design doc, the {segment}-design.md file wherever it sits under docs/intent/. When there is none, creates it with a stub header at docs/intent/[{parent}/]{segment}/{segment}-design.md, ending with the `## Decisions & Alternatives` table. The content is appended as given, at the end of the doc, so start it with its own `## ` heading: without one it joins the doc's last section, and a table there is read as decision rows. Fails if the segment has more than one design doc."
    )]
    async fn lid_append_to_design_doc(
        &self,
        Parameters(input): Parameters<AppendToDesignDocInput>,
    ) -> Result<String, String> {
        crate::tools::read_file::lid_append_to_design_doc(&self.registry, input)
            .await
            .map_err(|e| format!("error: {}", e.message))
    }
}

// `tool_handler` routes tools/list and tools/call to the router `#[tool_router]`
// builds; without it the trait's defaults answer with no tools. The macro
// generates an async `get_tool` with nothing to await.
#[allow(clippy::unused_async_trait_impl)]
#[tool_handler(router = self.tool_router)]
impl ServerHandler for LidMcpServer {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(Implementation::new("lid-mcp", env!("CARGO_PKG_VERSION")))
        .with_instructions(
            "LID MCP server — navigate and modify LID (Linked-Intent Development) projects. \
                 Every tool takes `project_root`: any directory inside the project, from which the \
                 project is discovered and read from disk on each call, so edits made with other \
                 tools are seen at once. lid_discover returns the canonical root. Failed calls set \
                 isError.",
        )
    }

    /// One resource per check, `lid://checks/<id>`: what it guards and how to
    /// clear its findings, the text `lidc explain <id>` prints.
    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, rmcp::ErrorData> {
        let resources = lid_core::CheckId::ALL
            .into_iter()
            .map(|id| {
                let e = id.explain();
                RawResource::new(format!("lid://checks/{}", id.as_str()), id.as_str())
                    .with_description(format!("{} ({})", e.summary, e.severity))
                    .no_annotation()
            })
            .collect();
        Ok(ListResourcesResult::with_all_items(resources))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResult, rmcp::ErrorData> {
        let id = request
            .uri
            .strip_prefix("lid://checks/")
            .and_then(|id| id.parse::<lid_core::CheckId>().ok())
            .ok_or_else(|| {
                rmcp::ErrorData::resource_not_found(format!("no resource {}", request.uri), None)
            })?;
        Ok(ReadResourceResult::new(vec![ResourceContents::text(
            crate::tools::explain_text(id),
            request.uri,
        )]))
    }
}
