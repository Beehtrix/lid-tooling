//! Path-prefix coherence check.
//!
//! A spec at `docs/intent/{a}/{b}/…-specs.md` should declare `prefix: A-B`
//! (folder names uppercased and joined by hyphens). This check warns when the
//! declared prefix doesn't match what the path implies, so teams can adopt the
//! LID 1.2.0 convention incrementally without an immediate hard failure.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::LidRepo;

use super::{Category, Check, CheckId, Finding, Location, Severity};

pub struct PathCoherentPrefixCheck;

impl Check for PathCoherentPrefixCheck {
    fn id(&self) -> CheckId {
        CheckId::PathCoherentPrefix
    }

    fn run(&self, repo: &LidRepo) -> Vec<Finding> {
        let mut findings = Vec::new();

        for spec_file in &repo.specs {
            let Some(declared) = &spec_file.prefix else {
                continue;
            };
            // LID 1.4: a prefix declared in the design doc is authoritative
            // and need not equal the folder path; compare against it.
            if let Some(design) = repo.design_prefix(spec_file) {
                if declared != &design {
                    findings.push(Finding {
                        related: Vec::new(),
                        check: CheckId::PathCoherentPrefix,
                        severity: Severity::Warning,
                        category: Category::Schema,
                        message: format!(
                            "declared prefix `{declared}` does not match the design doc's prefix `{design}`"
                        ),
                        location: Some(Location {
                            path: spec_file.path.clone(),
                            line: None,
                        }),
                        spec: None,
                        remediation: Some(format!(
                            "make the `prefix:` frontmatter `{design}` in both files, or drop it from the specs file"
                        )),
                    });
                }
                continue;
            }
            let Some(expected) = derive_prefix(&repo.root, &spec_file.path) else {
                continue;
            };
            if declared != &expected {
                findings.push(Finding {
                    related: Vec::new(),
                    check: CheckId::PathCoherentPrefix,
                    severity: Severity::Warning,
                    category: Category::Schema,
                    message: format!(
                        "declared prefix `{declared}` does not match path-derived prefix `{expected}`"
                    ),
                    location: Some(Location {
                        path: spec_file.path.clone(),
                        line: None,
                    }),
                    spec: None,
                    remediation: Some(format!(
                        "update `prefix:` frontmatter to `{expected}` or move the file to the matching `docs/intent/` folder"
                    )),
                });
            }
        }

        findings.extend(conflicting_design_prefixes(repo));
        findings
    }
}

/// One warning per `docs/intent/` folder whose design docs declare more
/// than one prefix: none of them then applies, and the folder path is used
/// instead, which is rarely what either author meant.
fn conflicting_design_prefixes(repo: &LidRepo) -> Vec<Finding> {
    let mut by_dir: BTreeMap<&Path, Vec<(&Path, &str)>> = BTreeMap::new();
    for doc in &repo.llds {
        let Some(prefix) = doc
            .prefix
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        else {
            continue;
        };
        let rel = doc.path.strip_prefix(&repo.root).unwrap_or(&doc.path);
        if !rel.starts_with("docs/intent") {
            continue;
        }
        if let Some(dir) = doc.path.parent() {
            by_dir.entry(dir).or_default().push((&doc.path, prefix));
        }
    }
    let mut findings = Vec::new();
    for mut docs in by_dir.into_values() {
        let distinct: BTreeSet<&str> = docs.iter().map(|(_, p)| *p).collect();
        if distinct.len() < 2 {
            continue;
        }
        docs.sort_unstable();
        let shown = |(path, prefix): &(&Path, &str)| {
            let name = path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            format!("`{prefix}` in {name}")
        };
        let list: Vec<String> = docs.iter().map(shown).collect();
        let (first, rest) = (docs[0].0, &docs[1..]);
        findings.push(Finding {
            related: rest
                .iter()
                .map(|(path, _)| Location {
                    path: path.to_path_buf(),
                    line: None,
                })
                .collect(),
            check: CheckId::PathCoherentPrefix,
            severity: Severity::Warning,
            category: Category::Schema,
            message: format!(
                "design docs in one folder declare different prefixes ({}); the folder path's prefix is used instead",
                list.join(", ")
            ),
            location: Some(Location {
                path: first.to_path_buf(),
                line: None,
            }),
            spec: None,
            remediation: Some(
                "declare the same `prefix:` in every design doc of the folder, or move a doc to its own segment folder"
                    .into(),
            ),
        });
    }
    findings
}

/// Derive the expected spec prefix from an absolute spec file path.
///
/// Strips `<root>/docs/intent/` and uppercases all remaining directory
/// components (not the filename itself), joining them with `-`. Returns
/// `None` when the file is not under `docs/intent/` or sits directly in
/// the intent root with no segment subdirectory.
pub(crate) fn derive_prefix(root: &Path, spec_path: &Path) -> Option<String> {
    let rel = spec_path.strip_prefix(root).ok()?;
    let under_intent = rel.strip_prefix("docs/intent").ok()?;
    let dir = under_intent.parent()?;
    let parts: Vec<String> = dir
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_uppercase)
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("-"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::*;
    use crate::LidRepo;
    use crate::model::{ArrowIndex, SpecFile, SpecLine, SpecStatus, Unmapped};

    fn spec_line(id: &str) -> SpecLine {
        SpecLine {
            id: crate::model::SpecId::parse(id).unwrap(),
            status: SpecStatus::Open,
            text: "stub".into(),
            line: 1,
        }
    }

    fn make_repo(root: &str, files: Vec<(&str, Option<&str>)>) -> LidRepo {
        let root = PathBuf::from(root);
        let specs = files
            .into_iter()
            .map(|(rel_path, prefix)| SpecFile {
                path: root.join(rel_path),
                specs: vec![],
                implementing_artifacts: vec![],
                lld: None,
                prefix: prefix.map(str::to_owned),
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

    // ── derive_prefix unit tests ──────────────────────────────────────────────

    #[test]
    fn derives_single_folder_prefix() {
        let root = PathBuf::from("/repo");
        let path = root.join("docs/intent/auth/auth-specs.md");
        assert_eq!(derive_prefix(&root, &path).unwrap(), "AUTH");
    }

    #[test]
    fn derives_two_folder_prefix() {
        let root = PathBuf::from("/repo");
        let path = root.join("docs/intent/peval/run/run-specs.md");
        assert_eq!(derive_prefix(&root, &path).unwrap(), "PEVAL-RUN");
    }

    #[test]
    fn derives_three_folder_prefix() {
        let root = PathBuf::from("/repo");
        let path = root.join("docs/intent/checkout/payment/gateway/gateway-specs.md");
        assert_eq!(
            derive_prefix(&root, &path).unwrap(),
            "CHECKOUT-PAYMENT-GATEWAY"
        );
    }

    #[test]
    fn derives_prefix_with_hyphenated_folder_name() {
        let root = PathBuf::from("/repo");
        let path = root.join("docs/intent/shortener-core/alias-gen-specs.md");
        assert_eq!(derive_prefix(&root, &path).unwrap(), "SHORTENER-CORE");
    }

    #[test]
    fn returns_none_for_file_directly_in_intent_root() {
        let root = PathBuf::from("/repo");
        let path = root.join("docs/intent/auth-specs.md");
        assert!(derive_prefix(&root, &path).is_none());
    }

    #[test]
    fn returns_none_for_file_outside_intent_dir() {
        let root = PathBuf::from("/repo");
        let path = root.join("docs/specs/auth-specs.md");
        assert!(derive_prefix(&root, &path).is_none());
    }

    // ── check integration tests ───────────────────────────────────────────────

    #[test]
    fn check_id_is_path_coherent_prefix() {
        assert_eq!(PathCoherentPrefixCheck.id(), CheckId::PathCoherentPrefix);
    }

    #[test]
    fn no_finding_when_prefix_matches_single_folder() {
        let repo = make_repo(
            "/fake/root",
            vec![("docs/intent/auth/auth-specs.md", Some("AUTH"))],
        );
        let found = PathCoherentPrefixCheck.run(&repo);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn no_finding_when_prefix_matches_nested_folder() {
        let repo = make_repo(
            "/fake/root",
            vec![("docs/intent/peval/run/run-specs.md", Some("PEVAL-RUN"))],
        );
        let found = PathCoherentPrefixCheck.run(&repo);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn warning_when_declared_prefix_does_not_match_path() {
        let repo = make_repo(
            "/fake/root",
            vec![("docs/intent/auth/auth-specs.md", Some("STORE"))],
        );
        let findings = PathCoherentPrefixCheck.run(&repo);
        assert_eq!(findings.len(), 1);
        let f = &findings[0];
        assert_eq!(f.severity, Severity::Warning);
        assert_eq!(f.check, CheckId::PathCoherentPrefix);
        assert!(f.message.contains("STORE"), "message: {}", f.message);
        assert!(f.message.contains("AUTH"), "message: {}", f.message);
    }

    #[test]
    fn warning_when_nested_prefix_partially_wrong() {
        let repo = make_repo(
            "/fake/root",
            vec![("docs/intent/peval/run/run-specs.md", Some("PEVAL"))],
        );
        let findings = PathCoherentPrefixCheck.run(&repo);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.contains("PEVAL-RUN"));
    }

    #[test]
    fn skips_spec_file_with_no_declared_prefix() {
        let repo = make_repo("/fake/root", vec![("docs/intent/auth/auth-specs.md", None)]);
        let found = PathCoherentPrefixCheck.run(&repo);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn skips_spec_file_outside_intent_dir() {
        let repo = make_repo(
            "/fake/root",
            vec![("docs/specs/auth-specs.md", Some("AUTH"))],
        );
        let found = PathCoherentPrefixCheck.run(&repo);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn each_mismatched_file_gets_its_own_finding() {
        let repo = make_repo(
            "/fake/root",
            vec![
                ("docs/intent/auth/auth-specs.md", Some("WRONG")),
                ("docs/intent/api/api-specs.md", Some("WRONG")),
                ("docs/intent/billing/billing-specs.md", Some("BILLING")),
            ],
        );
        let findings = PathCoherentPrefixCheck.run(&repo);
        assert_eq!(findings.len(), 2);
    }

    #[test]
    fn finding_location_points_at_spec_file() {
        let repo = make_repo(
            "/fake/root",
            vec![("docs/intent/auth/auth-specs.md", Some("WRONG"))],
        );
        let findings = PathCoherentPrefixCheck.run(&repo);
        let loc = findings[0].location.as_ref().unwrap();
        assert!(loc.path.ends_with("auth-specs.md"));
        assert!(loc.line.is_none());
    }

    #[test]
    fn finding_includes_remediation_hint() {
        let repo = make_repo(
            "/fake/root",
            vec![("docs/intent/auth/auth-specs.md", Some("WRONG"))],
        );
        let findings = PathCoherentPrefixCheck.run(&repo);
        assert!(findings[0].remediation.is_some());
    }

    fn with_design_prefix(spec_prefix: &str) -> LidRepo {
        let mut repo = make_repo(
            "/fake/root",
            vec![(
                "docs/intent/task-tracker/task-tracker-specs.md",
                Some(spec_prefix),
            )],
        );
        repo.llds.push(crate::model::LldDoc {
            path: repo
                .root
                .join("docs/intent/task-tracker/task-tracker-design.md"),
            prefix: Some("TASK".into()),
            decisions_table: false,
            decisions: vec![],
            spec_lines: vec![],
        });
        repo
    }

    #[test]
    fn design_doc_prefix_replaces_the_folder_path() {
        let found = PathCoherentPrefixCheck.run(&with_design_prefix("TASK"));
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn warning_when_declared_prefix_differs_from_design_doc() {
        let findings = PathCoherentPrefixCheck.run(&with_design_prefix("TT"));
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(
            findings[0].message.contains("design doc's prefix `TASK`"),
            "message: {}",
            findings[0].message
        );
    }

    #[test]
    fn design_docs_in_one_folder_with_different_prefixes_warn_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let intent = root.join("docs/intent/auth");
        std::fs::create_dir_all(&intent).unwrap();
        std::fs::create_dir_all(root.join("docs/arrows")).unwrap();
        std::fs::write(
            root.join("docs/arrows/index.yaml"),
            "schema_version: 2\narrows: {}\n",
        )
        .unwrap();
        std::fs::write(intent.join("auth-design.md"), "---\nprefix: A\n---\n# a\n").unwrap();
        std::fs::write(intent.join("login-design.md"), "---\nprefix: B\n---\n# b\n").unwrap();
        std::fs::write(intent.join("auth-specs.md"), "# auth specs\n").unwrap();
        let repo = LidRepo::discover(root).unwrap();
        let findings = PathCoherentPrefixCheck.run(&repo);
        assert_eq!(findings.len(), 1, "{findings:?}");
        let f = &findings[0];
        assert_eq!(f.severity, Severity::Warning);
        assert!(
            f.message
                .contains("`A` in auth-design.md, `B` in login-design.md"),
            "{}",
            f.message
        );
        assert!(
            f.location
                .as_ref()
                .unwrap()
                .path
                .ends_with("auth-design.md")
        );
        assert_eq!(f.related.len(), 1);
        assert!(f.related[0].path.ends_with("login-design.md"));

        // The same prefix twice is no conflict.
        std::fs::write(intent.join("login-design.md"), "---\nprefix: A\n---\n# b\n").unwrap();
        let repo = LidRepo::discover(root).unwrap();
        assert_eq!(PathCoherentPrefixCheck.run(&repo).len(), 0);
    }

    #[test]
    fn spec_file_produces_spec_line_using_helper() {
        // Ensure the spec_line helper itself doesn't panic.
        let line = spec_line("AUTH-001");
        assert_eq!(line.id.as_str(), "AUTH-001");
    }
}
