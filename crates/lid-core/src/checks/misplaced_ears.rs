//! Misplaced EARS check.
//!
//! Implements the mechanical screen of §6 of the LID audit checklist
//! (SCALE-MAINT-031): an EARS requirement line (`- [x] **ID**: …`) must be
//! defined in a node's `*-specs.md`, never in a design doc or in the root
//! high-level design. A requirement defined in a design doc is invisible
//! to the spec-file checks, and drifts from the specs file it duplicates.
//!
//! Each spec-shaped line in a node design doc or in
//! `docs/high-level-design.md` yields one Warning, in the upstream message
//! shape:
//!
//! `{segment}: misplaced EARS — {ID} defined in {design-doc} (line N);
//! suggest extracting to {node}-specs.md`
//!
//! The suggestion names the specs file that already defines the ID when
//! there is one (the design-doc copy is then a second definition),
//! otherwise the node's sibling `<node>-specs.md`. Lines inside fenced code
//! blocks and HTML comments are examples, not definitions, and are skipped
//! by the parser. The judgment pass (prose that restates a requirement
//! without the spec-line syntax) needs reading for meaning and is out of
//! scope.

use std::path::Path;

use crate::LidRepo;
use crate::model::{LldDoc, SpecLine};

use super::{Category, Check, CheckId, Finding, Location, Severity};

pub struct MisplacedEarsCheck;

impl Check for MisplacedEarsCheck {
    fn id(&self) -> CheckId {
        CheckId::MisplacedEars
    }

    fn run(&self, repo: &LidRepo) -> Vec<Finding> {
        let mut findings = Vec::new();
        for doc in &repo.llds {
            for line in &doc.spec_lines {
                findings.push(finding(repo, doc, line, false));
            }
        }
        if let Some(hld) = &repo.root_hld {
            for line in &hld.spec_lines {
                findings.push(finding(repo, hld, line, true));
            }
        }
        findings
    }
}

fn finding(repo: &LidRepo, doc: &LldDoc, line: &SpecLine, is_root_hld: bool) -> Finding {
    let node = if is_root_hld {
        "root".to_owned()
    } else {
        doc.path
            .parent()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .unwrap_or("root")
            .to_owned()
    };
    let doc_rel = display_relative(repo, &doc.path);
    let target = suggested_specs_file(repo, doc, line, &node, is_root_hld);
    Finding {
        related: Vec::new(),
        check: CheckId::MisplacedEars,
        severity: Severity::Warning,
        category: Category::Lint,
        message: format!(
            "{node}: misplaced EARS — {} defined in {doc_rel} (line {}); suggest extracting to {target}",
            line.id, line.line
        ),
        location: Some(Location {
            path: doc.path.clone(),
            line: Some(line.line),
        }),
        spec: Some(line.id.clone()),
        remediation: Some(
            "move the requirement to the node's specs file and leave a reference to its spec ID in the design doc"
                .to_owned(),
        ),
    }
}

/// Where the requirement should live: the specs file that already defines
/// the ID, else the design doc's sibling `<node>-specs.md`.
fn suggested_specs_file(
    repo: &LidRepo,
    doc: &LldDoc,
    line: &SpecLine,
    node: &str,
    is_root_hld: bool,
) -> String {
    if let Some(file) = repo
        .specs
        .iter()
        .find(|f| f.specs.iter().any(|s| s.id == line.id))
    {
        return display_relative(repo, &file.path);
    }
    if is_root_hld {
        return "the specs file of the node that owns it (`docs/intent/<node>/<node>-specs.md`)"
            .to_owned();
    }
    match doc.path.parent() {
        Some(dir) => display_relative(repo, &dir.join(format!("{node}-specs.md"))),
        None => format!("{node}-specs.md"),
    }
}

fn display_relative(repo: &LidRepo, path: &Path) -> String {
    path.strip_prefix(&repo.root)
        .unwrap_or(path)
        .display()
        .to_string()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::*;
    use crate::model::{ArrowIndex, SpecFile, SpecId, SpecStatus, Unmapped};

    const ROOT: &str = "/fake/root";

    fn spec_line(id: &str, line: usize) -> SpecLine {
        SpecLine {
            id: SpecId::parse(id).unwrap(),
            status: SpecStatus::Implemented,
            text: "The system shall do X.".to_owned(),
            line,
        }
    }

    fn doc(rel: &str, lines: Vec<SpecLine>) -> LldDoc {
        LldDoc {
            prefix: None,
            decisions_table: false,
            path: PathBuf::from(ROOT).join(rel),
            decisions: vec![],
            spec_lines: lines,
        }
    }

    fn repo(llds: Vec<LldDoc>, root_hld: Option<LldDoc>, specs: Vec<SpecFile>) -> LidRepo {
        LidRepo {
            root: PathBuf::from(ROOT),
            index: ArrowIndex {
                problems: Vec::new(),
                settings: crate::model::Settings::default(),
                schema_version: 2,
                last_updated: None,
                taxonomy: BTreeMap::new(),
                arrows: BTreeMap::new(),
                unmapped: Unmapped::default(),
            },
            specs,
            llds,
            arrow_docs: vec![],
            citations: vec![],
            decision_docs: vec![],
            root_hld,
        }
    }

    #[test]
    fn check_id_is_misplaced_ears() {
        assert_eq!(MisplacedEarsCheck.id(), CheckId::MisplacedEars);
    }

    #[test]
    fn spec_line_in_design_doc_is_flagged_with_upstream_message() {
        let r = repo(
            vec![doc(
                "docs/intent/auth/auth-design.md",
                vec![spec_line("AUTH-002", 5)],
            )],
            None,
            vec![],
        );
        let f = MisplacedEarsCheck.run(&r);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].check, CheckId::MisplacedEars);
        assert_eq!(f[0].severity, Severity::Warning);
        assert_eq!(f[0].category, Category::Lint);
        assert_eq!(
            f[0].message,
            "auth: misplaced EARS — AUTH-002 defined in docs/intent/auth/auth-design.md (line 5); suggest extracting to docs/intent/auth/auth-specs.md"
        );
        assert_eq!(f[0].spec.as_ref().unwrap().as_str(), "AUTH-002");
        let loc = f[0].location.as_ref().unwrap();
        assert_eq!(
            loc.path,
            PathBuf::from(ROOT).join("docs/intent/auth/auth-design.md")
        );
        assert_eq!(loc.line, Some(5));
        assert!(f[0].remediation.is_some());
    }

    #[test]
    fn suggestion_names_the_specs_file_that_already_defines_the_id() {
        let specs = vec![SpecFile {
            path: PathBuf::from(ROOT).join("docs/intent/core/core-specs.md"),
            specs: vec![spec_line("CORE-001", 3)],
            implementing_artifacts: vec![],
            lld: None,
            prefix: None,
            malformed: vec![],
        }];
        let r = repo(
            vec![doc(
                "docs/intent/auth/auth-design.md",
                vec![spec_line("CORE-001", 9)],
            )],
            None,
            specs,
        );
        let f = MisplacedEarsCheck.run(&r);
        assert_eq!(f.len(), 1);
        assert!(
            f[0].message
                .ends_with("suggest extracting to docs/intent/core/core-specs.md"),
            "{}",
            f[0].message
        );
    }

    #[test]
    fn root_hld_spec_line_uses_root_segment_and_generic_target() {
        let r = repo(
            vec![],
            Some(doc(
                "docs/high-level-design.md",
                vec![spec_line("APP-001", 12)],
            )),
            vec![],
        );
        let f = MisplacedEarsCheck.run(&r);
        assert_eq!(f.len(), 1);
        assert_eq!(
            f[0].message,
            "root: misplaced EARS — APP-001 defined in docs/high-level-design.md (line 12); suggest extracting to the specs file of the node that owns it (`docs/intent/<node>/<node>-specs.md`)"
        );
        assert!(!f[0].message.contains('{'));
    }

    #[test]
    fn each_line_gets_its_own_finding() {
        let r = repo(
            vec![doc(
                "docs/intent/auth/auth-design.md",
                vec![spec_line("AUTH-001", 4), spec_line("AUTH-002", 7)],
            )],
            Some(doc(
                "docs/high-level-design.md",
                vec![spec_line("APP-001", 2)],
            )),
            vec![],
        );
        let lines: Vec<Option<usize>> = MisplacedEarsCheck
            .run(&r)
            .iter()
            .map(|f| f.location.as_ref().unwrap().line)
            .collect();
        assert_eq!(lines, vec![Some(4), Some(7), Some(2)]);
    }

    #[test]
    fn docs_without_spec_lines_yield_nothing() {
        let r = repo(
            vec![doc("docs/intent/auth/auth-design.md", vec![])],
            Some(doc("docs/high-level-design.md", vec![])),
            vec![],
        );
        assert_eq!(MisplacedEarsCheck.run(&r).len(), 0);
        assert_eq!(MisplacedEarsCheck.run(&repo(vec![], None, vec![])).len(), 0);
    }
}
