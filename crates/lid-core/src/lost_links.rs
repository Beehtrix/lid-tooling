//! Specs whose links were lost since a base revision.
//!
//! Flipping a spec from `[x]` to `[ ]`, or deleting it together with its
//! citations, leaves a project that every other check accepts. Comparing
//! against the project at a base revision catches both. LID allows removing
//! specs that are no longer wanted, so the findings are warnings.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::LidRepo;
use crate::checks::{Category, CheckId, Finding, Location, Severity};
use crate::model::{SpecFile, SpecId, SpecLine, SpecStatus};

fn cited(repo: &LidRepo) -> BTreeSet<&SpecId> {
    repo.citations
        .iter()
        .filter(|c| c.kind.is_source_reference())
        .map(|c| &c.id)
        .collect()
}

fn defined(repo: &LidRepo) -> BTreeMap<&SpecId, (&SpecFile, &SpecLine)> {
    let mut out = BTreeMap::new();
    for file in &repo.specs {
        for line in &file.specs {
            out.entry(&line.id).or_insert((file, line));
        }
    }
    out
}

/// Report each spec that at `base` was implemented `[x]` and cited by tests
/// or code, and at `head` is cited by neither and is either gone or no
/// longer implemented. `rev` names the base in the messages.
#[must_use]
pub fn lost_links(base: &LidRepo, head: &LidRepo, rev: &str) -> Vec<Finding> {
    let base_cited = cited(base);
    let head_cited = cited(head);
    let head_defined = defined(head);
    let mut findings = Vec::new();
    for (id, (file, line)) in defined(base) {
        if line.status != SpecStatus::Implemented
            || !base_cited.contains(id)
            || head_cited.contains(id)
        {
            continue;
        }
        let (message, location, remediation) = match head_defined.get(id) {
            None => {
                let rel = file.path.strip_prefix(&base.root).unwrap_or(&file.path);
                (
                    format!(
                        "spec `{id}` was implemented and cited at {rev}; it was deleted together with its last citation"
                    ),
                    Location {
                        path: head.root.join(rel),
                        line: None,
                    },
                    format!(
                        "restore `{id}` and a `@spec {id}` citation if the behaviour is still wanted; otherwise accept the removal"
                    ),
                )
            }
            Some((head_file, head_line)) => {
                let marker = match head_line.status {
                    SpecStatus::Implemented => continue,
                    SpecStatus::Open => "[ ]",
                    SpecStatus::Deferred => "[D]",
                };
                (
                    format!(
                        "spec `{id}` was implemented and cited at {rev}; it is now {marker} and nothing cites it"
                    ),
                    Location {
                        path: head_file.path.clone(),
                        line: Some(head_line.line),
                    },
                    format!(
                        "restore the `[x]` marker and a `@spec {id}` citation if it is still implemented; otherwise accept the change"
                    ),
                )
            }
        };
        findings.push(Finding {
            check: CheckId::LostLinks,
            severity: Severity::Warning,
            category: Category::Coverage,
            message,
            location: Some(location),
            spec: Some(id.clone()),
            remediation: Some(remediation),
            related: Vec::new(),
        });
    }
    findings
}

/// Load the project at `rev` and compare `head` with it.
///
/// # Errors
/// A [`LostLinksError`] when the revision cannot be extracted or holds no
/// loadable LID project at the same place.
pub fn lost_links_since(head: &LidRepo, rev: &str) -> Result<Vec<Finding>, LostLinksError> {
    let (_dir, root) = crate::git::project_at(&head.root, rev)?;
    let base = load_base(&root, rev)?;
    Ok(lost_links(&base, head, rev))
}

/// The base project of the last [`lost_links_since_cached`], kept by the
/// project it was compared with and the commit its revision named, so a
/// comparison against a revision that has not moved is not extracted again.
#[derive(Debug, Default)]
pub struct BaseCache {
    entry: Option<CachedBase>,
    extractions: usize,
}

#[derive(Debug)]
struct CachedBase {
    head_root: PathBuf,
    commit: String,
    base: LidRepo,
}

impl BaseCache {
    /// How many times a base project has been extracted from git.
    #[must_use]
    pub fn extractions(&self) -> usize {
        self.extractions
    }
}

/// [`lost_links_since`], reusing the base project in `cache` while `rev`
/// still names the same commit. Resolving `rev` runs `git rev-parse` each
/// time; only a moved revision runs `git archive` again.
///
/// # Errors
/// As [`lost_links_since`].
pub fn lost_links_since_cached(
    head: &LidRepo,
    rev: &str,
    cache: &mut BaseCache,
) -> Result<Vec<Finding>, LostLinksError> {
    let commit = crate::git::commit_of(&head.root, rev)?;
    let entry = match cache.entry.take() {
        Some(e) if e.head_root == head.root && e.commit == commit => e,
        _ => {
            let (_dir, root) = crate::git::project_at(&head.root, &commit)?;
            let base = load_base(&root, rev)?;
            cache.extractions += 1;
            CachedBase {
                head_root: head.root.clone(),
                commit,
                base,
            }
        }
    };
    let findings = lost_links(&entry.base, head, rev);
    cache.entry = Some(entry);
    Ok(findings)
}

fn load_base(root: &Path, rev: &str) -> Result<LidRepo, LostLinksError> {
    let missing = || LostLinksError::NoProject {
        rev: rev.to_owned(),
    };
    if !root
        .join("docs")
        .join("arrows")
        .join("index.yaml")
        .is_file()
    {
        return Err(missing());
    }
    LidRepo::discover(root).map_err(|source| LostLinksError::Load {
        rev: rev.to_owned(),
        source,
    })
}

/// Why the base project could not be compared.
#[derive(Debug, thiserror::Error)]
pub enum LostLinksError {
    #[error(transparent)]
    Git(#[from] crate::git::GitError),
    #[error("there is no LID project at this path in `{rev}`")]
    NoProject { rev: String },
    #[error("loading the project at `{rev}`: {source}")]
    Load {
        rev: String,
        #[source]
        source: crate::LidError,
    },
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::model::{ArrowIndex, CitationKind, SpecCitation, Unmapped};

    fn repo(root: &str, specs: &[(&str, SpecStatus)], cites: &[(&str, CitationKind)]) -> LidRepo {
        let root = PathBuf::from(root);
        LidRepo {
            root_hld: None,
            skipped: Vec::new(),
            specs: vec![SpecFile {
                path: root.join("docs/intent/auth/auth-specs.md"),
                specs: specs
                    .iter()
                    .enumerate()
                    .map(|(i, (id, s))| SpecLine {
                        id: SpecId::parse(id).unwrap(),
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
            index: ArrowIndex {
                problems: Vec::new(),
                settings: crate::model::Settings::default(),
                schema_version: 2,
                last_updated: None,
                taxonomy: std::collections::BTreeMap::new(),
                arrows: std::collections::BTreeMap::new(),
                unmapped: Unmapped::default(),
            },
            root,
            llds: vec![],
            arrow_docs: vec![],
            citations: cites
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

    use SpecStatus::{Deferred, Implemented, Open};

    fn base() -> LidRepo {
        repo(
            "/base",
            &[
                ("AUTH-001", Implemented),
                ("AUTH-002", Implemented),
                ("AUTH-003", Implemented),
                ("AUTH-004", Implemented),
                ("AUTH-005", Implemented),
                ("AUTH-006", Open),
            ],
            &[
                ("AUTH-001", CitationKind::Test),
                ("AUTH-002", CitationKind::Code),
                ("AUTH-003", CitationKind::Test),
                ("AUTH-004", CitationKind::Test),
                ("AUTH-005", CitationKind::Test),
                ("AUTH-006", CitationKind::Test),
            ],
        )
    }

    #[test]
    fn downgraded_and_deleted_specs_are_reported() {
        // AUTH-001 downgraded, AUTH-002 deferred, AUTH-003 deleted,
        // AUTH-004 still cited, AUTH-005 still implemented, AUTH-006 was open.
        let head = repo(
            "/head",
            &[
                ("AUTH-001", Open),
                ("AUTH-002", Deferred),
                ("AUTH-004", Open),
                ("AUTH-005", Implemented),
            ],
            &[("AUTH-004", CitationKind::Test)],
        );
        let f = lost_links(&base(), &head, "main");
        let got: Vec<_> = f
            .iter()
            .map(|f| {
                (
                    f.message.as_str(),
                    f.location.as_ref().unwrap().path.clone(),
                    f.location.as_ref().unwrap().line,
                )
            })
            .collect();
        let spec_file = PathBuf::from("/head/docs/intent/auth/auth-specs.md");
        assert_eq!(
            got,
            [
                (
                    "spec `AUTH-001` was implemented and cited at main; it is now [ ] and nothing cites it",
                    spec_file.clone(),
                    Some(5)
                ),
                (
                    "spec `AUTH-002` was implemented and cited at main; it is now [D] and nothing cites it",
                    spec_file.clone(),
                    Some(6)
                ),
                (
                    "spec `AUTH-003` was implemented and cited at main; it was deleted together with its last citation",
                    spec_file,
                    None
                ),
            ]
        );
        for finding in &f {
            assert_eq!(finding.check, CheckId::LostLinks);
            assert_eq!(finding.severity, Severity::Warning);
            assert_eq!(finding.category, Category::Coverage);
            assert!(finding.spec.is_some() && finding.remediation.is_some());
        }
    }

    #[test]
    fn a_doc_only_citation_at_head_does_not_count() {
        let head = repo(
            "/head",
            &[("AUTH-001", Open)],
            &[("AUTH-001", CitationKind::Other)],
        );
        let f = lost_links(&base(), &head, "HEAD~1");
        assert!(
            f.iter()
                .any(|f| f.spec.as_ref().unwrap().as_str() == "AUTH-001")
        );
    }

    #[test]
    fn a_doc_only_citation_at_base_does_not_count() {
        let base = repo(
            "/base",
            &[("AUTH-001", Implemented)],
            &[("AUTH-001", CitationKind::Other)],
        );
        let head = repo("/head", &[("AUTH-001", Open)], &[]);
        assert_eq!(lost_links(&base, &head, "main").len(), 0);
    }

    #[test]
    fn an_unchanged_project_has_no_lost_links() {
        assert_eq!(
            lost_links(&base(), &base(), "HEAD"),
            Vec::<crate::checks::Finding>::new()
        );
    }
}
