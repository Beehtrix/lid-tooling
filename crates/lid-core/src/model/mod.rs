//! Typed data model for LID artifacts.
//!
//! Each submodule owns one family of types; downstream code should depend
//! on the smallest module that fits rather than glob-importing from here.

pub mod arrow;
pub mod arrow_doc;
pub mod citation;
pub mod decision_doc;
pub mod ids;
pub mod lld;
pub mod spec;

pub use arrow::{
    ArrowIndex, EarsLintSettings, Edge, EdgeKind, IndexProblem, ParseStatusError, Segment,
    Settings, Status, Unmapped, UnmappedDocs,
};
pub(crate) use arrow_doc::reference_section;
pub use arrow_doc::{ArrowDoc, ArrowReferences, KNOWN_REFERENCE_SECTIONS};
pub use citation::{CitationKind, SpecCitation};
pub use decision_doc::{DecisionDoc, DecisionScope};
pub use ids::{GitSha, SegmentId, SpecId};
pub use lld::{DecisionRow, LldDoc};
pub use spec::{
    MalformedSpecLine, MalformedSpecReason, SpecCounts, SpecFile, SpecLine, SpecStatus,
};
