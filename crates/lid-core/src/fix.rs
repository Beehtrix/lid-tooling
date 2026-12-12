//! Mechanical fixes for findings: the spec-marker changes `lid-lsp` offers
//! as quick fixes, for every finding at once.
//!
//! - `spec-status-counts` (an open or deferred spec cited from code or
//!   tests): mark it implemented.
//! - `coverage` (an implemented spec no test cites): mark it open, only when
//!   nothing cites it at all; a spec cited from code is implemented, and
//!   marking it open would only trade one finding for another.
//!
//! A spec ID defined more than once gets no fix: which line to change is
//! the duplicate's own problem. An undefined citation (`reverse-orphan`)
//! gets none either, since the fix is a requirement only a person can write,
//! or a typo in the citation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::LidRepo;
use crate::checks::{CheckId, Finding};
use crate::edit::{self, EditError};
use crate::model::{SpecId, SpecStatus};

/// One spec-marker change that resolves a finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fix {
    /// The check whose finding this resolves.
    pub check: CheckId,
    pub spec: SpecId,
    /// The specs file, relative to the project root.
    pub path: PathBuf,
    /// 1-based line of the spec.
    pub line: usize,
    pub from: SpecStatus,
    pub to: SpecStatus,
}

impl Fix {
    /// What the fix does, as the editor's quick fix names it.
    #[must_use]
    pub fn title(&self) -> String {
        format!("Mark {} {}", self.spec, status_word(self.to))
    }

    /// [`Fix::path`] with `/` separators on every platform, as JSON output
    /// gives paths.
    #[must_use]
    pub fn path_str(&self) -> String {
        self.path.to_string_lossy().replace('\\', "/")
    }
}

/// The word for `status` in a fix title: `open`, `implemented`, `deferred`.
#[must_use]
pub fn status_word(status: SpecStatus) -> &'static str {
    match status {
        SpecStatus::Open => "open",
        SpecStatus::Implemented => "implemented",
        SpecStatus::Deferred => "deferred",
    }
}

/// The marker a spec at `status` should get to resolve a `check` finding,
/// given whether code or tests cite it; `None` when there is no mechanical
/// fix. The one rule behind both `lidc fix` and `lid-lsp`'s quick fixes.
#[must_use]
pub fn target_status(check: CheckId, status: SpecStatus, cited: bool) -> Option<SpecStatus> {
    match (check, status) {
        (CheckId::SpecStatusCounts, SpecStatus::Open | SpecStatus::Deferred) if cited => {
            Some(SpecStatus::Implemented)
        }
        (CheckId::Coverage, SpecStatus::Implemented) if !cited => Some(SpecStatus::Open),
        _ => None,
    }
}

/// The fixes for `findings`, one per spec, in file and line order.
#[must_use]
pub fn fixes(repo: &LidRepo, findings: &[Finding]) -> Vec<Fix> {
    let mut defined: BTreeMap<&SpecId, Vec<(&PathBuf, usize, SpecStatus)>> = BTreeMap::new();
    for file in &repo.specs {
        for s in &file.specs {
            defined
                .entry(&s.id)
                .or_default()
                .push((&file.path, s.line, s.status));
        }
    }
    let cited: BTreeSet<&SpecId> = repo
        .citations
        .iter()
        .filter(|c| c.kind.is_source_reference())
        .map(|c| &c.id)
        .collect();

    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for f in findings {
        let Some(id) = &f.spec else { continue };
        let Some([(path, line, status)]) = defined.get(id).map(Vec::as_slice) else {
            continue;
        };
        let Some(to) = target_status(f.check, *status, cited.contains(id)) else {
            continue;
        };
        if seen.insert(id.clone()) {
            out.push(Fix {
                check: f.check,
                spec: id.clone(),
                path: path.strip_prefix(&repo.root).unwrap_or(path).to_path_buf(),
                line: *line,
                from: *status,
                to,
            });
        }
    }
    out.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    out
}

/// A fix that could not be written, and the fixes written before it, which
/// stay written: each fix is its own atomic file write.
#[derive(Debug)]
pub struct ApplyError {
    /// The fixes that were written, in order.
    pub written: Vec<Fix>,
    /// The fix whose write failed.
    pub failed: Fix,
    /// How many fixes there were to write.
    pub planned: usize,
    pub source: EditError,
}

impl Fix {
    /// `Mark AUTH-001 implemented at docs/intent/auth/auth-specs.md:3`.
    fn located(&self) -> String {
        format!(
            "{} at {}:{}",
            self.title(),
            self.path.to_string_lossy().replace('\\', "/"),
            self.line
        )
    }
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} failed after {} of {} fixes were written",
            self.failed.located(),
            self.written.len(),
            self.planned
        )?;
        if !self.written.is_empty() {
            let written: Vec<String> = self.written.iter().map(Fix::located).collect();
            write!(f, " ({})", written.join(", "))?;
        }
        // The cause last, so `lidc` does not print it twice.
        write!(f, ": {}", self.source)
    }
}

impl std::error::Error for ApplyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// Write `fixes` to their specs files, in order.
///
/// # Errors
/// An [`ApplyError`] for the first fix that could not be written, naming the
/// fixes before it, which stay written.
pub fn apply(repo: &LidRepo, fixes: &[Fix]) -> Result<(), Box<ApplyError>> {
    for (i, fix) in fixes.iter().enumerate() {
        if let Err(source) = edit::set_spec_status(repo, &fix.spec, fix.to) {
            return Err(Box::new(ApplyError {
                written: fixes[..i].to_vec(),
                failed: fix.clone(),
                planned: fixes.len(),
                source,
            }));
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn the_target_status_depends_on_the_citations() {
        use SpecStatus::{Deferred, Implemented, Open};
        let t = target_status;
        assert_eq!(t(CheckId::SpecStatusCounts, Open, true), Some(Implemented));
        assert_eq!(
            t(CheckId::SpecStatusCounts, Deferred, true),
            Some(Implemented)
        );
        assert_eq!(t(CheckId::SpecStatusCounts, Open, false), None);
        assert_eq!(t(CheckId::Coverage, Implemented, false), Some(Open));
        assert_eq!(t(CheckId::Coverage, Implemented, true), None);
        assert_eq!(t(CheckId::Orphan, Open, true), None);
    }
    use crate::checks::default_checks;

    fn repo(dir: &std::path::Path) -> LidRepo {
        let w = |rel: &str, text: &str| {
            let p = dir.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        };
        w(
            "docs/arrows/index.yaml",
            "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
        );
        w("docs/arrows/auth.md", "# auth\n");
        w(
            "docs/intent/auth/auth-specs.md",
            "# auth\n\n- [ ] **AUTH-001**: a.\n- [x] **AUTH-002**: b.\n- [x] **AUTH-003**: c.\n- [D] **AUTH-004**: d.\n",
        );
        // AUTH-001 open but tested; AUTH-002 implemented, cited by nothing;
        // AUTH-003 implemented, cited from code only; AUTH-004 deferred, cited.
        w("tests/a.rs", "// @spec AUTH-001\n");
        w("src/b.rs", "// @spec AUTH-003, AUTH-004\n");
        LidRepo::discover(dir).unwrap()
    }

    fn all_findings(repo: &LidRepo) -> Vec<Finding> {
        default_checks().iter().flat_map(|c| c.run(repo)).collect()
    }

    #[test]
    fn each_fixable_finding_gets_the_marker_the_editor_offers() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repo(dir.path());

        let got: Vec<(String, String)> = fixes(&repo, &all_findings(&repo))
            .iter()
            .map(|f| (f.spec.to_string(), f.title()))
            .collect();

        assert_eq!(
            got,
            [
                ("AUTH-001".into(), "Mark AUTH-001 implemented".into()),
                ("AUTH-002".into(), "Mark AUTH-002 open".into()),
                ("AUTH-004".into(), "Mark AUTH-004 implemented".into()),
            ]
        );
    }

    #[test]
    fn applying_the_fixes_clears_their_findings() {
        let dir = tempfile::tempdir().unwrap();
        let before = repo(dir.path());
        let planned = fixes(&before, &all_findings(&before));

        apply(&before, &planned).unwrap();

        let after = LidRepo::discover(dir.path()).unwrap();
        assert_eq!(fixes(&after, &all_findings(&after)), []);
        let text = fs::read_to_string(dir.path().join("docs/intent/auth/auth-specs.md")).unwrap();
        assert!(text.contains("- [x] **AUTH-001**"), "{text}");
        assert!(text.contains("- [ ] **AUTH-002**"), "{text}");
        assert!(text.contains("- [x] **AUTH-003**"), "{text}");
    }

    #[test]
    fn fix_path_str_uses_forward_slashes() {
        let fix = Fix {
            check: CheckId::Coverage,
            spec: SpecId::parse("AUTH-001").unwrap(),
            path: PathBuf::from("docs\\intent\\a-specs.md"),
            line: 3,
            from: SpecStatus::Implemented,
            to: SpecStatus::Open,
        };

        assert_eq!(fix.path_str(), "docs/intent/a-specs.md");
    }

    #[test]
    fn a_duplicated_id_gets_no_fix() {
        let dir = tempfile::tempdir().unwrap();
        let _ = repo(dir.path());
        fs::write(
            dir.path().join("docs/intent/auth/auth-specs.md"),
            "# auth\n\n- [ ] **AUTH-001**: a.\n- [ ] **AUTH-001**: again.\n",
        )
        .unwrap();
        let repo = LidRepo::discover(dir.path()).unwrap();

        assert_eq!(fixes(&repo, &all_findings(&repo)), []);
    }
}
