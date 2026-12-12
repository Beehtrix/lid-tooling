use lid_core::edit::EditError;
use lid_core::query::QueryError;
use rmcp::model::ErrorData;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum McpToolError {
    #[error("not a LID repository: {0}")]
    NotALidRepo(String),

    /// `docs/arrows/index.yaml` exists but the project does not load from it.
    #[error("invalid index: {0}")]
    InvalidIndex(String),

    #[error("schema_version {found} is not supported (supported: {supported:?})")]
    UnsupportedSchemaVersion {
        found: u32,
        supported: &'static [u32],
    },

    #[error("segment not found: {0}")]
    SegmentNotFound(String),

    #[error("spec not found: {0}")]
    SpecNotFound(String),

    #[error("segment already exists: {0}")]
    DuplicateSegment(String),

    #[error("spec already exists: {0}")]
    DuplicateSpec(String),

    #[error("invalid segment id: {0}")]
    InvalidSegmentId(String),

    #[error("invalid spec id: {0}")]
    InvalidSpecId(String),

    #[error("invalid status: {0}")]
    InvalidStatus(String),

    #[error("{0}")]
    InvalidInput(String),

    #[error("path is outside the project: {0}")]
    PathOutsideProject(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// `lid_fix` stopped at a fix it could not write; the message names the
    /// fixes written before it.
    #[error("{0}")]
    FixesPartlyWritten(String),
}

impl From<EditError> for McpToolError {
    fn from(e: EditError) -> Self {
        match e {
            EditError::InvalidSegmentId(s) => Self::InvalidSegmentId(s),
            EditError::InvalidSpecId(s) => Self::InvalidSpecId(s),
            EditError::InvalidStatus(s) => Self::InvalidStatus(s),
            EditError::DuplicateSegment(s) => Self::DuplicateSegment(s),
            EditError::DuplicateSpec(s) => Self::DuplicateSpec(s),
            EditError::SegmentNotFound(s) => Self::SegmentNotFound(s),
            EditError::SpecNotFound(s) => Self::SpecNotFound(s),
            e @ (EditError::PrefixMismatch { .. } | EditError::OwnedByOtherFile { .. }) => {
                Self::InvalidSpecId(e.to_string())
            }
            e @ (EditError::InvalidDetail(_)
            | EditError::SectionNotFound(_)
            | EditError::InvalidSpecText(_)
            | EditError::InvalidNext(_)
            | EditError::InvalidIndex(_)
            | EditError::InvalidRelation(_)
            | EditError::ConnectionNotFound { .. }
            | EditError::NeedsSchema2(_)) => Self::InvalidInput(e.to_string()),
            EditError::Io(e) => Self::Io(e),
        }
    }
}

impl From<QueryError> for McpToolError {
    fn from(e: QueryError) -> Self {
        match e {
            QueryError::UnknownSegment(s) => Self::SegmentNotFound(s),
            QueryError::UnknownSpec(s) => Self::SpecNotFound(s),
            e @ (QueryError::NoSpecsFile(_)
            | QueryError::NoPrefix(_)
            | QueryError::InvalidNext { .. }) => Self::InvalidInput(e.to_string()),
        }
    }
}

impl From<McpToolError> for ErrorData {
    fn from(e: McpToolError) -> Self {
        ErrorData::invalid_params(e.to_string(), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_errors_map_to_tool_errors() {
        let prefix = EditError::PrefixMismatch {
            id: "X-1".into(),
            prefix: "Y".into(),
        };
        assert!(matches!(
            McpToolError::from(prefix),
            McpToolError::InvalidSpecId(m) if m.contains("X-1") && m.contains('Y')
        ));
        assert!(matches!(
            McpToolError::from(EditError::SegmentNotFound("auth".into())),
            McpToolError::SegmentNotFound(s) if s == "auth"
        ));
        let missing = EditError::ConnectionNotFound {
            segment: "auth".into(),
            target: "billing".into(),
        };
        assert!(matches!(
            McpToolError::from(missing),
            McpToolError::InvalidInput(m) if m.contains("auth") && m.contains("billing")
        ));
        assert!(matches!(
            McpToolError::from(EditError::InvalidRelation("loop".into())),
            McpToolError::InvalidInput(_)
        ));
    }
}
