//! Code-coverage check (opt-in).
//!
//! The counterpart of [`super::coverage`]: a spec marked `[x]` claims to be
//! implemented, so some production code should cite it. Only
//! `CitationKind::Code` citations count; a test citation shows the spec
//! works, not where it lives. Runs only when a project asks for it (see
//! [`CheckId::is_opt_in`]).

use std::collections::BTreeSet;

use crate::LidRepo;
use crate::model::{CitationKind, SpecId, SpecStatus};

use super::{Category, Check, CheckId, Finding, Location, Severity};

pub struct CodeCoverageCheck;

impl Check for CodeCoverageCheck {
    fn id(&self) -> CheckId {
        CheckId::CodeCoverage
    }

    fn run(&self, repo: &LidRepo) -> Vec<Finding> {
        let in_code: BTreeSet<&SpecId> = repo
            .citations
            .iter()
            .filter(|c| c.kind == CitationKind::Code)
            .map(|c| &c.id)
            .collect();
        let mut findings = Vec::new();
        for file in &repo.specs {
            for line in &file.specs {
                if line.status != SpecStatus::Implemented || in_code.contains(&line.id) {
                    continue;
                }
                findings.push(Finding {
                    related: Vec::new(),
                    check: CheckId::CodeCoverage,
                    severity: Severity::Warning,
                    category: Category::Coverage,
                    message: format!(
                        "spec `{}` is marked [x] (implemented) but no code cites it",
                        line.id
                    ),
                    location: Some(Location {
                        path: file.path.clone(),
                        line: Some(line.line),
                    }),
                    spec: Some(line.id.clone()),
                    remediation: Some(format!(
                        "cite `{id}` with `@spec {id}` from the code that implements it, or mark it `[ ]`",
                        id = line.id
                    )),
                });
            }
        }
        findings
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::*;
    use crate::model::{ArrowIndex, SpecCitation, SpecFile, SpecLine, Unmapped};

    fn repo(statuses: &[SpecStatus], citations: &[(&str, CitationKind)]) -> LidRepo {
        let root = PathBuf::from("/fake/root");
        LidRepo {
            root_hld: None,
            skipped: Vec::new(),
            specs: vec![SpecFile {
                path: root.join("docs/intent/auth/auth-specs.md"),
                specs: statuses
                    .iter()
                    .enumerate()
                    .map(|(i, s)| SpecLine {
                        id: SpecId::parse(&format!("AUTH-{:03}", i + 1)).unwrap(),
                        status: *s,
                        text: "The system shall work.".into(),
                        line: i + 5,
                    })
                    .collect(),
                implementing_artifacts: vec![],
                lld: None,
                prefix: None,
                malformed: vec![],
            }],
            root,
            index: ArrowIndex {
                problems: Vec::new(),
                settings: crate::model::Settings::default(),
                schema_version: 2,
                last_updated: None,
                taxonomy: BTreeMap::new(),
                arrows: BTreeMap::new(),
                unmapped: Unmapped::default(),
            },
            llds: vec![],
            arrow_docs: vec![],
            citations: citations
                .iter()
                .enumerate()
                .map(|(i, (id, kind))| SpecCitation {
                    id: SpecId::parse(id).unwrap(),
                    file: PathBuf::from(format!("f{i}.rs")),
                    line: 1,
                    kind: *kind,
                })
                .collect(),
            decision_docs: vec![],
        }
    }

    #[test]
    fn a_test_only_citation_is_still_reported() {
        let f = CodeCoverageCheck.run(&repo(
            &[SpecStatus::Implemented],
            &[("AUTH-001", CitationKind::Test)],
        ));
        assert_eq!(f.len(), 1);
        assert_eq!(
            f[0].message,
            "spec `AUTH-001` is marked [x] (implemented) but no code cites it"
        );
        assert_eq!(f[0].severity, Severity::Warning);
        assert_eq!(f[0].category, Category::Coverage);
        assert_eq!(f[0].spec.as_ref().unwrap().as_str(), "AUTH-001");
        assert_eq!(f[0].location.as_ref().unwrap().line, Some(5));
    }

    #[test]
    fn a_code_citation_clears_it() {
        let f = CodeCoverageCheck.run(&repo(
            &[SpecStatus::Implemented],
            &[("AUTH-001", CitationKind::Code)],
        ));
        assert!(f.is_empty(), "{f:?}");
    }

    #[test]
    fn open_and_deferred_specs_are_not_reported() {
        let f = CodeCoverageCheck.run(&repo(&[SpecStatus::Open, SpecStatus::Deferred], &[]));
        assert!(f.is_empty(), "{f:?}");
    }
}
