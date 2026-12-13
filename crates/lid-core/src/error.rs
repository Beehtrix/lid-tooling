//! Domain error type for `lid-core`.
//!
//! Adapters (`lid-cli`, `lid-lsp`) typically wrap this in `anyhow::Error`
//! for ergonomic propagation at their boundary; the library itself never
//! reaches for `anyhow`.

use std::io;
use std::path::PathBuf;

use thiserror::Error;

/// Top-level error returned by `lid-core` operations.
///
/// Marked `#[non_exhaustive]` so new variants (one per parser/check group)
/// can be added without a breaking change.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum LidError {
    /// Filesystem error encountered while reading a LID artifact.
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    /// YAML deserialization error. `hint` says what LID expects when the
    /// file parses as YAML but is not in LID's index format; it comes first,
    /// so the message still ends with its source.
    #[error("YAML parse error in {path}: {}{source}", hint_prefix(hint.as_deref()))]
    Yaml {
        path: PathBuf,
        #[source]
        source: Box<serde_yaml_ng::Error>,
        hint: Option<String>,
    },

    /// Markdown parse error with file + line context.
    ///
    /// Not produced by the current loaders: problems in spec-file content
    /// are reported as findings. Kept because `LidError` is a public
    /// `#[non_exhaustive]` enum that downstream code may match on.
    ///
    /// Carries an opaque source so that any validation error
    /// (`InvalidSpecId`, future variants) can be wrapped with a locatable
    /// position without forcing every markdown caller to know which
    /// concrete variant is underneath.
    #[error("{path}:{line}: {source}")]
    Markdown {
        path: PathBuf,
        line: usize,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync + 'static>,
    },

    /// A `SpecId` failed validation against the `^[A-Z][A-Z0-9-]+$` shape.
    #[error("invalid spec id {value:?}: {reason}")]
    InvalidSpecId { value: String, reason: &'static str },

    /// A `GitSha` failed validation against the 7..=40 hex-digit shape.
    #[error("invalid git sha {value:?}: {reason}")]
    InvalidGitSha { value: String, reason: &'static str },

    /// A `SegmentId` failed validation against the kebab-case shape.
    #[error("invalid segment id {value:?}: {reason}")]
    InvalidSegmentId { value: String, reason: &'static str },

    /// No LID repository (no `docs/arrows/index.yaml`) was found at or above
    /// the starting path during discovery.
    #[error("no LID repository found at or above {start}")]
    NotALidRepo { start: PathBuf },

    /// `docs/arrows/index.yaml` resolves outside the project or to a hidden
    /// file (a symlink). Only the path is reported: its content is not ours.
    #[error(
        "{path} resolves outside the project or to a hidden file; LID reads only files inside it"
    )]
    IndexOutsideProject { path: PathBuf },

    /// The project's `schema_version` is not in `SUPPORTED_SCHEMA_VERSIONS`.
    ///
    /// Returned by `LidRepo::discover` before any artifact loading so that
    /// callers never receive a partially-loaded repo from an unknown layout.
    #[error("schema_version {found} is not supported (supported: {supported:?})")]
    UnsupportedSchemaVersion {
        found: u32,
        supported: &'static [u32],
    },
}

/// Convenience alias for results carrying a [`LidError`].
pub type Result<T, E = LidError> = core::result::Result<T, E>;

fn hint_prefix(hint: Option<&str>) -> String {
    hint.map(|h| format!("{h}. The parser said: "))
        .unwrap_or_default()
}

impl LidError {
    /// The file (and 1-based line, when known) this error points at, so an
    /// editor can show it there. `None` when the error names no file;
    /// callers pick a fallback rather than drop the error.
    #[must_use]
    pub fn location(&self) -> Option<crate::checks::Location> {
        use crate::checks::Location;
        match self {
            Self::Io { path, .. } => Some(Location {
                path: path.clone(),
                line: None,
            }),
            Self::Yaml { path, source, .. } => Some(Location {
                path: path.clone(),
                line: source.location().map(|l| l.line()),
            }),
            Self::Markdown { path, line, .. } => Some(Location {
                path: path.clone(),
                line: Some(*line),
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn yaml_errors_point_at_their_one_based_line() {
        let source =
            serde_yaml_ng::from_str::<std::collections::BTreeMap<String, u32>>("a: 1\nb: [\n")
                .unwrap_err();
        let line = source.location().unwrap().line();
        let err = LidError::Yaml {
            path: PathBuf::from("docs/arrows/index.yaml"),
            source: Box::new(source),
            hint: None,
        };
        let loc = err.location().unwrap();
        assert_eq!(loc.path, PathBuf::from("docs/arrows/index.yaml"));
        assert_eq!(loc.line, Some(line));
        assert!(line >= 2, "1-based line of the unclosed list, got {line}");
    }

    #[test]
    fn markdown_and_io_errors_carry_their_path() {
        let md = LidError::Markdown {
            path: PathBuf::from("a-specs.md"),
            line: 7,
            source: "bad".into(),
        };
        assert_eq!(md.location().unwrap().line, Some(7));
        let io = LidError::Io {
            path: PathBuf::from("x.md"),
            source: io::Error::other("gone"),
        };
        let loc = io.location().unwrap();
        assert_eq!((loc.path, loc.line), (PathBuf::from("x.md"), None));
    }

    #[test]
    fn errors_without_a_file_have_no_location() {
        let e = LidError::NotALidRepo {
            start: PathBuf::from("/x"),
        };
        assert!(e.location().is_none());
        let e = LidError::UnsupportedSchemaVersion {
            found: 9,
            supported: &[2],
        };
        assert!(e.location().is_none());
    }
}
