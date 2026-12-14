//! Spec-ID format compliance / uniqueness check.
//!
//! Format: a spec-shaped line whose ID fails `SpecId::parse` (no digit,
//! say), or that misses the spec-line grammar by its indent, bullet,
//! status marker, ID case or punctuation, is not loaded as a spec. The
//! parser records it in `SpecFile::malformed`, and this check reports
//! each one as an error at its line, so a spec meant to be checked is
//! never silently left out, and one bad line never stops the other checks.
//!
//! Uniqueness: spec IDs are stable and globally unique across the
//! project. Two spec lines sharing an ID is a hard error.
//!
//! Reuse-after-deletion detection (the same ID resurrected after a
//! previous deletion) needs git history and lands with the Wave 3
//! staleness checks.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::LidRepo;
use crate::model::{MalformedSpecReason, SpecId};

const INVALID_ID_FIX: &str =
    "fix the spec ID so it matches `^[A-Z][A-Z0-9]*(-[A-Z0-9]+)+$` and contains a digit";
const INVALID_NEXT_FIX: &str =
    "write `next:` as a whole number, one past the highest spec number ever issued, or remove it";
const NEAR_MISS_FIX: &str =
    "write it as `- [x] **ID**: text`, at the start of the line, with `[ ]`, `[x]` or `[D]`";

use super::{Category, Check, CheckId, Finding, Location, Severity};

pub struct SpecIdFormatCheck;

impl Check for SpecIdFormatCheck {
    fn id(&self) -> CheckId {
        CheckId::SpecIdFormat
    }

    fn run(&self, repo: &LidRepo) -> Vec<Finding> {
        // Spec ID -> ordered list of every occurrence (file, line).
        let mut occurrences: BTreeMap<&SpecId, Vec<(&PathBuf, usize)>> = BTreeMap::new();
        for spec_file in &repo.specs {
            for line in &spec_file.specs {
                occurrences
                    .entry(&line.id)
                    .or_default()
                    .push((&spec_file.path, line.line));
            }
        }

        let mut findings = Vec::new();
        for spec_file in &repo.specs {
            for bad in &spec_file.malformed {
                let (what, not_loaded, remediation) = match &bad.reason {
                    MalformedSpecReason::InvalidId { .. } => ("spec line", "", INVALID_ID_FIX),
                    MalformedSpecReason::InvalidNext { .. } => (
                        "frontmatter",
                        "; no spec ID is offered for this file until it is fixed",
                        INVALID_NEXT_FIX,
                    ),
                    _ => ("spec line", "; it is not loaded as a spec", NEAR_MISS_FIX),
                };
                findings.push(Finding {
                    related: Vec::new(),
                    check: CheckId::SpecIdFormat,
                    severity: Severity::Error,
                    category: Category::Schema,
                    message: format!("malformed {what}: {}{not_loaded}", bad.reason),
                    location: Some(Location {
                        path: spec_file.path.clone(),
                        line: Some(bad.line),
                    }),
                    spec: None,
                    remediation: Some(remediation.into()),
                });
            }
        }

        // Prefix-consistency: if a spec file declares `prefix: P`, every ID must start with `{P}-`.
        for spec_file in &repo.specs {
            if let Some(prefix) = &spec_file.prefix {
                let expected = format!("{prefix}-");
                for line in &spec_file.specs {
                    if !line.id.as_str().starts_with(&expected) {
                        findings.push(Finding {
                            related: Vec::new(),
                            check: CheckId::SpecIdFormat,
                            severity: Severity::Warning,
                            category: Category::Schema,
                            message: format!(
                                "spec ID `{}` does not start with declared prefix `{prefix}`",
                                line.id
                            ),
                            location: Some(Location {
                                path: spec_file.path.clone(),
                                line: Some(line.line),
                            }),
                            spec: Some(line.id.clone()),
                            remediation: Some(format!(
                                "rename ID to start with `{prefix}-` or update the `prefix:` frontmatter"
                            )),
                        });
                    }
                }
            }
        }

        findings.extend(ownership_findings(repo));

        for (id, locs) in &occurrences {
            if locs.len() < 2 {
                continue;
            }
            // First occurrence is treated as the "primary" definition;
            // each subsequent occurrence is the duplicate finding.
            let (primary_path, primary_line) = locs[0];
            for (dup_path, dup_line) in locs.iter().skip(1) {
                findings.push(Finding {
                    related: vec![Location {
                        path: primary_path.clone(),
                        line: Some(primary_line),
                    }],
                    check: CheckId::SpecIdFormat,
                    severity: Severity::Error,
                    category: Category::Schema,
                    message: format!(
                        "duplicate spec ID `{id}` (first defined at `{}`:{primary_line})",
                        display_relative(repo, primary_path),
                    ),
                    location: Some(Location {
                        path: (*dup_path).clone(),
                        line: Some(*dup_line),
                    }),
                    spec: Some((*id).clone()),
                    remediation: Some(
                        "rename one of the occurrences; spec IDs are unique across the project"
                            .to_owned(),
                    ),
                });
            }
        }
        findings
    }
}

/// IDs whose longest-prefix owner is another spec file.
fn ownership_findings(repo: &LidRepo) -> Vec<Finding> {
    let mut findings = Vec::new();
    // Ownership: an ID belongs to the file whose effective prefix is the
    // longest that matches it, so `TASK-TRACKER-001` in a `TASK` file is
    // misplaced when a `TASK-TRACKER` file exists. A starts-with test on the
    // declared prefix alone cannot see this.
    for spec_file in &repo.specs {
        let declared_ok = |id: &SpecId| {
            spec_file
                .prefix
                .as_ref()
                .is_none_or(|p| id.as_str().starts_with(&format!("{p}-")))
        };
        for line in &spec_file.specs {
            if !declared_ok(&line.id) {
                continue; // already reported against the declared prefix
            }
            let owners = repo.spec_files_owning(&line.id);
            let Some(owner) = owners.first() else {
                continue;
            };
            if owners.iter().any(|f| f.path == spec_file.path) {
                continue;
            }
            let owner_prefix = repo.effective_prefix(owner).unwrap_or_default();
            findings.push(Finding {
                related: vec![Location {
                    path: owner.path.clone(),
                    line: None,
                }],
                check: CheckId::SpecIdFormat,
                severity: Severity::Warning,
                category: Category::Schema,
                message: format!(
                    "spec ID `{}` belongs to `{}`, whose prefix `{owner_prefix}` is the longest match",
                    line.id,
                    display_relative(repo, &owner.path),
                ),
                location: Some(Location {
                    path: spec_file.path.clone(),
                    line: Some(line.line),
                }),
                spec: Some(line.id.clone()),
                remediation: Some(format!(
                    "move the spec to `{}`, or give it an ID with this file's prefix",
                    display_relative(repo, &owner.path)
                )),
            });
        }
    }
    findings
}

fn display_relative(repo: &LidRepo, path: &std::path::Path) -> String {
    repo.display_path(path)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::model::{
        ArrowIndex, MalformedSpecLine, MalformedSpecReason, SpecFile, SpecLine, SpecStatus,
        Unmapped,
    };

    fn spec_line(id: &str, line: usize) -> SpecLine {
        SpecLine {
            id: SpecId::parse(id).unwrap(),
            status: SpecStatus::Implemented,
            text: "stub".into(),
            line,
        }
    }

    fn make_repo(files: Vec<(&str, Vec<SpecLine>)>) -> LidRepo {
        let root = PathBuf::from("/fake/root");
        let specs = files
            .into_iter()
            .map(|(name, lines)| SpecFile {
                path: root.join("docs/specs").join(name),
                specs: lines,
                implementing_artifacts: vec![],
                lld: None,
                prefix: None,
                malformed: vec![],
            })
            .collect();
        LidRepo {
            root_hld: None,
            skipped: Vec::new(),
            root,
            index: ArrowIndex {
                problems: Vec::new(),
                settings: crate::model::Settings::default(),
                schema_version: 1,
                last_updated: None,
                taxonomy: BTreeMap::new(),
                arrows: BTreeMap::new(),
                unmapped: Unmapped::default(),
            },
            specs,
            llds: vec![],
            arrow_docs: vec![],
            citations: vec![],
            decision_docs: vec![],
        }
    }

    fn malformed(line: usize, id: &str) -> MalformedSpecLine {
        MalformedSpecLine {
            line,
            text: format!("- [ ] **{id}**: x"),
            reason: MalformedSpecReason::InvalidId {
                id: id.into(),
                detail: "must contain at least one digit".into(),
            },
        }
    }

    #[test]
    fn malformed_spec_line_is_an_error_at_its_location() {
        let mut repo = make_repo(vec![("auth-specs.md", vec![spec_line("AUTH-001", 5)])]);
        repo.specs[0].malformed.push(malformed(7, "AUTH-ABC"));
        let findings = SpecIdFormatCheck.run(&repo);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        let f = &findings[0];
        assert_eq!(f.check, CheckId::SpecIdFormat);
        assert_eq!(f.severity, Severity::Error);
        assert_eq!(f.category, Category::Schema);
        assert_eq!(f.spec, None);
        assert_eq!(
            f.location,
            Some(Location {
                path: PathBuf::from("/fake/root/docs/specs/auth-specs.md"),
                line: Some(7),
            })
        );
        assert!(f.message.contains("AUTH-ABC"), "{}", f.message);
        assert!(f.message.contains("at least one digit"), "{}", f.message);
        assert!(f.remediation.is_some());
    }

    #[test]
    fn near_miss_line_is_one_error_naming_the_reason_and_the_canonical_form() {
        let mut repo = make_repo(vec![("auth-specs.md", vec![spec_line("AUTH-001", 5)])]);
        repo.specs[0].malformed.push(MalformedSpecLine {
            line: 9,
            text: "  - [x] **AUTH-001**: indented duplicate".into(),
            reason: MalformedSpecReason::Indented,
        });
        let findings = SpecIdFormatCheck.run(&repo);
        assert_eq!(
            findings.len(),
            1,
            "a near miss reusing an ID is no duplicate: {findings:?}"
        );
        let f = &findings[0];
        assert_eq!(f.severity, Severity::Error);
        assert_eq!(f.category, Category::Schema);
        assert_eq!(f.spec, None);
        assert_eq!(f.location.as_ref().and_then(|l| l.line), Some(9));
        assert_eq!(
            f.message,
            "malformed spec line: the line is indented; it is not loaded as a spec"
        );
        assert_eq!(
            f.remediation.as_deref(),
            Some(
                "write it as `- [x] **ID**: text`, at the start of the line, with `[ ]`, `[x]` or `[D]`"
            )
        );
    }

    #[test]
    fn invalid_id_keeps_its_id_remediation() {
        let mut repo = make_repo(vec![("auth-specs.md", vec![])]);
        repo.specs[0].malformed.push(malformed(3, "AUTH-ABC"));
        let findings = SpecIdFormatCheck.run(&repo);
        assert_eq!(
            findings[0].remediation.as_deref(),
            Some(
                "fix the spec ID so it matches `^[A-Z][A-Z0-9]*(-[A-Z0-9]+)+$` and contains a digit"
            )
        );
    }

    #[test]
    fn malformed_lines_in_each_file_are_reported_separately() {
        let mut repo = make_repo(vec![
            ("auth-specs.md", vec![spec_line("AUTH-001", 5)]),
            ("billing-specs.md", vec![spec_line("BILL-001", 5)]),
        ]);
        repo.specs[0].malformed.push(malformed(6, "AUTH-ABC"));
        repo.specs[1].malformed.push(malformed(6, "AUTH-ABC"));
        let findings = SpecIdFormatCheck.run(&repo);
        assert_eq!(findings.len(), 2, "got {findings:?}");
        assert!(
            findings
                .iter()
                .all(|f| f.severity == Severity::Error && f.spec.is_none())
        );
        let paths: Vec<_> = findings
            .iter()
            .map(|f| f.location.as_ref().map(|l| l.path.clone()))
            .collect();
        assert_eq!(
            paths,
            vec![
                Some(PathBuf::from("/fake/root/docs/specs/auth-specs.md")),
                Some(PathBuf::from("/fake/root/docs/specs/billing-specs.md")),
            ]
        );
    }

    #[test]
    fn unique_ids_yield_no_findings() {
        let repo = make_repo(vec![
            (
                "auth-specs.md",
                vec![spec_line("AUTH-001", 5), spec_line("AUTH-002", 6)],
            ),
            ("billing-specs.md", vec![spec_line("BILL-001", 5)]),
        ]);
        let findings = SpecIdFormatCheck.run(&repo);
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn duplicate_within_same_file_is_flagged() {
        let repo = make_repo(vec![(
            "auth-specs.md",
            vec![spec_line("AUTH-001", 5), spec_line("AUTH-001", 12)],
        )]);
        let findings = SpecIdFormatCheck.run(&repo);
        assert_eq!(findings.len(), 1);
        let f = &findings[0];
        assert_eq!(f.severity, Severity::Error);
        assert_eq!(f.category, Category::Schema);
        assert!(f.message.contains("AUTH-001"));
        let loc = f.location.as_ref().unwrap();
        // The *second* occurrence is reported as the duplicate.
        assert_eq!(loc.line, Some(12));
    }

    #[test]
    fn duplicate_across_files_is_flagged() {
        let repo = make_repo(vec![
            ("auth-specs.md", vec![spec_line("AUTH-001", 7)]),
            ("billing-specs.md", vec![spec_line("AUTH-001", 3)]),
        ]);
        let findings = SpecIdFormatCheck.run(&repo);
        assert_eq!(findings.len(), 1);
        // Primary is auth-specs (first by sorted path); duplicate is in billing.
        let loc = findings[0].location.as_ref().unwrap();
        assert!(loc.path.ends_with("billing-specs.md"), "loc={loc:?}");
        assert!(
            findings[0].message.contains("auth-specs.md"),
            "expected message to mention the primary location, got {}",
            findings[0].message
        );
    }

    #[test]
    fn triple_occurrence_produces_two_findings() {
        let repo = make_repo(vec![(
            "auth-specs.md",
            vec![
                spec_line("AUTH-001", 5),
                spec_line("AUTH-001", 7),
                spec_line("AUTH-001", 9),
            ],
        )]);
        let findings = SpecIdFormatCheck.run(&repo);
        assert_eq!(findings.len(), 2);
    }

    #[test]
    fn finding_carries_the_offending_spec_id() {
        let repo = make_repo(vec![(
            "auth-specs.md",
            vec![spec_line("AUTH-001", 5), spec_line("AUTH-001", 12)],
        )]);
        let findings = SpecIdFormatCheck.run(&repo);
        assert_eq!(findings[0].spec.as_ref().unwrap().as_str(), "AUTH-001");
    }

    #[test]
    fn check_id_is_spec_id_format() {
        assert_eq!(SpecIdFormatCheck.id(), CheckId::SpecIdFormat);
    }

    #[test]
    fn prefix_consistent_ids_yield_no_findings() {
        let root = PathBuf::from("/fake/root");
        let specs = vec![SpecFile {
            path: root.join("docs/specs/auth-specs.md"),
            specs: vec![spec_line("AUTH-001", 5), spec_line("AUTH-002", 6)],
            implementing_artifacts: vec![],
            lld: None,
            prefix: Some("AUTH".to_owned()),
            malformed: vec![],
        }];
        let repo = LidRepo {
            root_hld: None,
            skipped: Vec::new(),
            root,
            index: ArrowIndex {
                problems: Vec::new(),
                settings: crate::model::Settings::default(),
                schema_version: 1,
                last_updated: None,
                taxonomy: BTreeMap::new(),
                arrows: BTreeMap::new(),
                unmapped: Unmapped::default(),
            },
            specs,
            llds: vec![],
            arrow_docs: vec![],
            citations: vec![],
            decision_docs: vec![],
        };
        let findings = SpecIdFormatCheck.run(&repo);
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn prefix_mismatch_yields_warning() {
        let root = PathBuf::from("/fake/root");
        let specs = vec![SpecFile {
            path: root.join("docs/specs/auth-specs.md"),
            specs: vec![spec_line("AUTH-001", 5), spec_line("BILL-001", 6)],
            implementing_artifacts: vec![],
            lld: None,
            prefix: Some("AUTH".to_owned()),
            malformed: vec![],
        }];
        let repo = LidRepo {
            root_hld: None,
            skipped: Vec::new(),
            root,
            index: ArrowIndex {
                problems: Vec::new(),
                settings: crate::model::Settings::default(),
                schema_version: 1,
                last_updated: None,
                taxonomy: BTreeMap::new(),
                arrows: BTreeMap::new(),
                unmapped: Unmapped::default(),
            },
            specs,
            llds: vec![],
            arrow_docs: vec![],
            citations: vec![],
            decision_docs: vec![],
        };
        let findings = SpecIdFormatCheck.run(&repo);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, Severity::Warning);
        assert!(findings[0].message.contains("BILL-001"));
        assert!(findings[0].message.contains("AUTH"));
    }
}
