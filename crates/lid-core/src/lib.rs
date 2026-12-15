//! `lid-core` — engine for LID (Linked-Intent Development) tooling.
//!
//! Parses LID artifacts (`docs/arrows/index.yaml`, EARS spec files, LLDs,
//! arrow docs) and `@spec` annotations in source code, then runs the
//! deterministic coherence checks the methodology specifies.
//!
//! See <https://github.com/jszmajda/lid> for the methodology this crate
//! supports.

pub mod baseline;
pub mod checks;
pub mod edit;
pub mod error;
pub mod fix;
pub mod git;
pub mod junit;
pub mod lost_links;
pub mod model;
pub mod navigator;
pub mod parse;
pub mod proven;
pub mod query;
pub mod repo;
pub mod scaffold;
pub mod settings;
pub mod spec_ids;
pub mod stamp;
pub mod store;

#[cfg(test)]
mod test_support;

pub use checks::{Category, Check, CheckId, Finding, Location, Severity};
pub use error::{LidError, Result};
pub use model::{
    ArrowIndex, DecisionDoc, DecisionScope, GitSha, Segment, SegmentId, SpecId, Status, Unmapped,
};
pub use repo::{LidRepo, Skipped};
pub use store::{DocStore, Document};
