//! Typed model for EARS spec files (`docs/specs/*.md`).
//!
//! A spec file is a markdown document whose body lists requirement bullets
//! in the form:
//!
//! ```text
//! - [x] **AUTH-UI-001**: text of the requirement.
//! - [ ] **AUTH-UI-002**: another requirement.
//! - [D] **AUTH-UI-003**: deferred requirement.
//! ```
//!
//! Optionally, the file header carries pointers to the implementing
//! artifacts (LID-on-LID inverted reference) and the LLD that scopes the
//! spec.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::ids::SpecId;

/// Status marker on a spec line.
///
/// Maps to the `[x]` / `[ ]` / `[D]` checkbox the methodology uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpecStatus {
    /// `[x]` — implemented.
    Implemented,
    /// `[ ]` — active gap.
    Open,
    /// `[D]` — deferred (intentionally not implemented yet).
    Deferred,
}

impl SpecStatus {
    /// Return the canonical lowercase string matching the serde representation.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Implemented => "implemented",
            Self::Open => "open",
            Self::Deferred => "deferred",
        }
    }
}

impl std::str::FromStr for SpecStatus {
    type Err = String;

    /// Parse `open`, `implemented` or `deferred`, as `as_str` prints them.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "open" => Ok(Self::Open),
            "implemented" => Ok(Self::Implemented),
            "deferred" => Ok(Self::Deferred),
            other => Err(format!(
                "unknown status `{other}`: expected open, implemented or deferred"
            )),
        }
    }
}

impl std::fmt::Display for SpecStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One requirement line inside a spec file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecLine {
    pub id: SpecId,
    pub status: SpecStatus,
    /// The requirement text as authored (after the `**ID**:` prefix).
    pub text: String,
    /// 1-based line number in the source file.
    pub line: usize,
}

/// A parsed spec file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecFile {
    /// Path on disk, repo-relative when produced by `LidRepo::discover`.
    pub path: PathBuf,
    /// Spec lines, in source order.
    pub specs: Vec<SpecLine>,
    /// Files listed under `**Implementing artifacts**:` in the header.
    /// Empty when no such header is present (the common case).
    #[serde(default)]
    pub implementing_artifacts: Vec<PathBuf>,
    /// The LLD this spec file scopes, parsed from a `**LLD**: …` header
    /// line when present.
    #[serde(default)]
    pub lld: Option<PathBuf>,
    /// LID 1.2.0 path-concatenated EARS prefix declared in YAML frontmatter
    /// (`prefix: LID-CORE`). Authoritative over ID heuristics when present.
    #[serde(default)]
    pub prefix: Option<String>,
    /// Spec-shaped lines that define no spec, in source order. They are
    /// reported by the `spec-id-format` check rather than failing the load.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub malformed: Vec<MalformedSpecLine>,
}

/// A line that looks like a spec line but defines no spec.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MalformedSpecLine {
    /// 1-based line number in the spec file.
    pub line: usize,
    /// The whole line as written.
    pub text: String,
    pub reason: MalformedSpecReason,
}

/// Why a spec-shaped line defines no spec.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum MalformedSpecReason {
    /// The ID matches the spec-line shape but fails [`SpecId::parse`],
    /// e.g. it has no digit. `detail` is the parse error's reason.
    ///
    /// [`SpecId::parse`]: crate::model::SpecId::parse
    InvalidId { id: String, detail: String },
    /// The line starts with whitespace.
    Indented,
    /// The bullet is `*` or `+` rather than `-`.
    WrongBullet { bullet: char },
    /// Nothing separates the `-` from the status marker: `-[x]`.
    NoSpaceAfterBullet,
    /// The status marker is not one of `[ ]`, `[x]`, `[D]`; `marker` is what
    /// sits between the brackets.
    BadMarker { marker: String },
    /// The ID is written in lower case: `core-040`. (Mixed case such as
    /// `Phase-1` is read as an ordinary label, not as a spec.)
    LowercaseId { id: String },
    /// The colon is inside the bold ID: `**AUTH-001:**`.
    ColonInsideBold,
    /// The bold ID is not followed directly by its colon.
    NoColonAfterId,
    /// The ID is not in bold: `- [x] AUTH-001: text`.
    IdNotBold { id: String },
    /// Spec-shaped, but differs from `- [x] **ID**: text` in some other
    /// way, such as extra spaces or no text after the colon.
    NotCanonical,
    /// Not a spec line: the frontmatter's `next:` high-water mark is not a
    /// whole number (`next: 43 # keep`); `value` is what it says.
    InvalidNext { value: String },
}

impl std::fmt::Display for MalformedSpecReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { id, detail } => write!(f, "invalid spec ID `{id}`: {detail}"),
            Self::Indented => f.write_str("the line is indented"),
            Self::WrongBullet { bullet } => write!(f, "the bullet is `{bullet}`, not `-`"),
            Self::NoSpaceAfterBullet => f.write_str("no space after the `-` bullet"),
            Self::BadMarker { marker } => write!(
                f,
                "unknown status marker `[{marker}]` (use `[ ]`, `[x]` or `[D]`)"
            ),
            Self::LowercaseId { id } => write!(f, "spec ID `{id}` is in lower case"),
            Self::ColonInsideBold => f.write_str("the colon is inside the bold ID"),
            Self::NoColonAfterId => f.write_str("the bold ID is not followed directly by `:`"),
            Self::IdNotBold { id } => write!(f, "the ID is not in bold: write `**{id}**`"),
            Self::NotCanonical => f.write_str("unexpected spacing, or no text after the colon"),
            Self::InvalidNext { value } => {
                write!(f, "`next:` is `{value}`, not a whole number")
            }
        }
    }
}

/// How many specs of a file are in each status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpecCounts {
    pub implemented: usize,
    pub open: usize,
    pub deferred: usize,
}

impl SpecFile {
    /// Count this file's specs by status.
    #[must_use]
    pub fn status_counts(&self) -> SpecCounts {
        let mut c = SpecCounts::default();
        for s in &self.specs {
            match s.status {
                SpecStatus::Implemented => c.implemented += 1,
                SpecStatus::Open => c.open += 1,
                SpecStatus::Deferred => c.deferred += 1,
            }
        }
        c
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn malformed_is_omitted_when_empty_and_defaults_when_absent() {
        let old = r#"{"path":"a-specs.md","specs":[]}"#;
        let file: SpecFile = serde_json::from_str(old).unwrap();
        assert_eq!(file.malformed, vec![]);
        let json = serde_json::to_string(&file).unwrap();
        assert!(!json.contains("malformed"), "{json}");
    }

    #[test]
    fn malformed_reason_display_names_the_id_and_the_detail() {
        let reason = MalformedSpecReason::InvalidId {
            id: "CORE-ABC".into(),
            detail: "must contain at least one digit".into(),
        };
        assert_eq!(
            reason.to_string(),
            "invalid spec ID `CORE-ABC`: must contain at least one digit"
        );
    }

    #[test]
    fn near_miss_reasons_display_what_is_wrong() {
        use MalformedSpecReason as R;
        let cases = [
            (R::Indented, "the line is indented"),
            (R::WrongBullet { bullet: '+' }, "the bullet is `+`, not `-`"),
            (R::NoSpaceAfterBullet, "no space after the `-` bullet"),
            (
                R::BadMarker {
                    marker: String::new(),
                },
                "unknown status marker `[]` (use `[ ]`, `[x]` or `[D]`)",
            ),
            (
                R::LowercaseId {
                    id: "core-040".into(),
                },
                "spec ID `core-040` is in lower case",
            ),
            (R::ColonInsideBold, "the colon is inside the bold ID"),
            (
                R::NoColonAfterId,
                "the bold ID is not followed directly by `:`",
            ),
            (
                R::NotCanonical,
                "unexpected spacing, or no text after the colon",
            ),
        ];
        for (reason, text) in cases {
            assert_eq!(reason.to_string(), text);
        }
    }

    #[test]
    fn spec_status_as_str_matches_serde() {
        for v in [
            SpecStatus::Implemented,
            SpecStatus::Open,
            SpecStatus::Deferred,
        ] {
            let serde_form = serde_json::to_string(&v).unwrap();
            let serde_str = serde_form.trim_matches('"');
            assert_eq!(v.as_str(), serde_str);
            assert_eq!(v.to_string(), serde_str);
        }
    }

    #[test]
    fn spec_status_serializes_lowercase() {
        assert_eq!(
            serde_json::to_string(&SpecStatus::Implemented).unwrap(),
            "\"implemented\""
        );
        assert_eq!(
            serde_json::to_string(&SpecStatus::Open).unwrap(),
            "\"open\""
        );
        assert_eq!(
            serde_json::to_string(&SpecStatus::Deferred).unwrap(),
            "\"deferred\""
        );
    }

    #[test]
    fn spec_line_round_trips() {
        let line = SpecLine {
            id: SpecId::parse("AUTH-001").unwrap(),
            status: SpecStatus::Implemented,
            text: "When the user logs in, the system SHALL …".to_owned(),
            line: 42,
        };
        let json = serde_json::to_string(&line).unwrap();
        let back: SpecLine = serde_json::from_str(&json).unwrap();
        assert_eq!(back, line);
    }
}
