//! Typed model for per-segment arrow detail docs (`docs/arrows/{segment}.md`).
//!
//! Each arrow segment in `index.yaml` points to a markdown detail doc via
//! its `detail:` field. The doc's `## References` section is the
//! authoritative inventory of files that *belong* to the segment — the
//! audit-checklist's "reference coherence" check walks each path here and
//! asserts the target exists.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// The canonical `### {Kind}` subsection names recognised under `## References`.
///
/// A heading names one of these when it starts with it and names no
/// other. Any other H3 heading under `## References` is
/// collected as an `unrecognized_reference_sections` entry and surfaced by
/// the `arrow-doc-structure` check as an `Info` finding.
pub const KNOWN_REFERENCE_SECTIONS: &[&str] = &["HLD", "LLD", "EARS", "Tests", "Code"];

/// The [`KNOWN_REFERENCE_SECTIONS`] entry an `### heading` under
/// `## References` names, or `None`.
///
/// The heading's first word names the section, and anything after it is a
/// description: `Tests / Evals` and `Code (site sources)` read as `Tests` and
/// `Code`. The first word is the leading run of ASCII letters, digits, `-`
/// and `_`, and must equal a known name exactly, so `Ears`, `tests` and
/// `Code-review` name nothing. A heading whose later words include another
/// known name (`Tests / Code`) is ambiguous and names nothing either.
#[must_use]
pub(crate) fn reference_section(heading: &str) -> Option<&'static str> {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let first_end = heading.find(|c: char| !is_word(c)).unwrap_or(heading.len());
    let section = KNOWN_REFERENCE_SECTIONS
        .iter()
        .find(|known| **known == &heading[..first_end])?;
    let names_another = heading[first_end..]
        .split(|c: char| !is_word(c))
        .any(|word| KNOWN_REFERENCE_SECTIONS.contains(&word));
    (!names_another).then_some(*section)
}

/// Bullets under `## References / ### {Kind}` in an arrow doc, grouped by
/// the H3 subsection.
///
/// Bullets are stored as raw strings rather than `PathBuf` because the
/// upstream convention permits trailing annotations (e.g. `path.md §Section`
/// for HLD entries). Path resolution happens at check time, where each
/// consumer can decide how strict to be.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArrowReferences {
    #[serde(default)]
    pub hld: Vec<String>,
    #[serde(default)]
    pub lld: Vec<String>,
    #[serde(default)]
    pub ears: Vec<String>,
    #[serde(default)]
    pub tests: Vec<String>,
    #[serde(default)]
    pub code: Vec<String>,
}

/// A parsed arrow detail doc.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArrowDoc {
    /// Path on disk, repo-relative when produced by `LidRepo::discover`.
    pub path: PathBuf,
    pub references: ArrowReferences,
    /// H3 headings found under `## References` that name no section: their
    /// first word is not one of [`KNOWN_REFERENCE_SECTIONS`], or they name
    /// two. Populated by the parser;
    /// surfaced by the `arrow-doc-structure` check as `Info` findings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unrecognized_reference_sections: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::reference_section;

    #[test]
    fn a_heading_names_the_section_its_first_word_names() {
        for (heading, section) in [
            ("HLD", "HLD"),
            ("LLD", "LLD"),
            ("EARS", "EARS"),
            ("Tests", "Tests"),
            ("Code", "Code"),
            ("Tests / Evals", "Tests"),
            ("Tests / Build checks", "Tests"),
            ("Tests & Evals", "Tests"),
            ("Tests (evals)", "Tests"),
            ("Tests/Evals", "Tests"),
            ("Tests:", "Tests"),
            ("Code (site sources)", "Code"),
            ("Code (owned artifacts)", "Code"),
            ("EARS specs", "EARS"),
        ] {
            assert_eq!(reference_section(heading), Some(section), "{heading}");
        }
    }

    #[test]
    fn other_headings_name_no_section() {
        for heading in [
            "Test",
            "tests",
            "Ears",
            "lld",
            "Codebase",
            "Code-review",
            "Evals / Tests",
            "Sub-HLD",
            "Parent",
            "Reserved output namespace",
            "",
            "/ Tests",
        ] {
            assert_eq!(reference_section(heading), None, "{heading}");
        }
    }

    #[test]
    fn a_heading_that_names_two_sections_names_none() {
        for heading in [
            "Tests / Code",
            "HLD / LLD",
            "Code and Tests",
            "Tests (see EARS)",
        ] {
            assert_eq!(reference_section(heading), None, "{heading}");
        }
    }
}
