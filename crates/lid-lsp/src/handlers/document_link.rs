//! `textDocument/documentLink`: `detail:` paths in `docs/arrows/index.yaml`
//! and reference paths in arrow docs become links.
//!
//! `detail:` resolves against `docs/arrows/` (as the schema check does);
//! arrow-doc references against the repo root (as the reference checks do,
//! through the same `arrow_ref_path`). Only existing files get a link: a
//! link to a missing file would open an error, and `lidc check` already
//! reports missing targets.

use std::path::Path;

use super::position::byte_range_to_lsp_range;
use super::segment::span_range;
use lid_core::LidRepo;
use lid_core::parse::index_spans::index_spans;
use lid_core::parse::markdown::arrow_reference_spans;
use tower_lsp::lsp_types::{DocumentLink, Range, Url};

fn link(range: Range, target: &Path) -> Option<DocumentLink> {
    if !target.is_file() {
        return None;
    }
    Some(DocumentLink {
        range,
        target: Some(Url::from_file_path(target).ok()?),
        tooltip: None,
        data: None,
    })
}

fn resolve(base: &Path, path: &str) -> std::path::PathBuf {
    let p = Path::new(path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

/// A link on each `detail:` path in the index buffer `text`.
#[must_use]
pub fn links_for_index(repo: &LidRepo, text: &str) -> Vec<DocumentLink> {
    let arrows = repo.root.join("docs/arrows");
    index_spans(text)
        .segments
        .iter()
        .filter_map(|s| {
            let (path, span) = s.detail.as_ref()?;
            link(span_range(text, span)?, &resolve(&arrows, path))
        })
        .collect()
}

/// A link on each reference path under `## References` in the arrow-doc
/// buffer `text`.
#[must_use]
pub fn links_for_arrow_doc(repo: &LidRepo, text: &str) -> Vec<DocumentLink> {
    arrow_reference_spans(text)
        .iter()
        .filter_map(|r| {
            let start = r.byte_range.start;
            let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
            let line_idx = text[..start].matches('\n').count();
            let line = text[line_start..].lines().next()?;
            let range = byte_range_to_lsp_range(
                u32::try_from(line_idx).ok()?,
                line,
                &(start - line_start..r.byte_range.end - line_start),
            );
            link(range, &resolve(&repo.root, &r.path))
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;

    use lid_core::{ArrowIndex, Unmapped};
    use tower_lsp::lsp_types::Position;

    use super::*;

    fn repo_at(root: &Path) -> LidRepo {
        LidRepo {
            root_hld: None,
            skipped: Vec::new(),
            root: root.to_path_buf(),
            index: ArrowIndex {
                problems: Vec::new(),
                settings: lid_core::model::Settings::default(),
                schema_version: 2,
                last_updated: None,
                taxonomy: BTreeMap::new(),
                arrows: BTreeMap::new(),
                unmapped: Unmapped::default(),
            },
            specs: vec![],
            llds: vec![],
            arrow_docs: vec![],
            citations: vec![],
            decision_docs: vec![],
        }
    }

    fn tempdir_with(files: &[&str]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        for f in files {
            let p = root.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        (dir, root)
    }

    fn range(line: u32, start: u32, end: u32) -> Range {
        Range {
            start: Position {
                line,
                character: start,
            },
            end: Position {
                line,
                character: end,
            },
        }
    }

    #[test]
    fn detail_links_to_the_arrow_doc_when_it_exists() {
        let (_d, root) = tempdir_with(&["docs/arrows/auth.md"]);
        let text = "arrows:\n  auth:\n    detail: auth.md\n  billing:\n    detail: billing.md\n";
        let links = links_for_index(&repo_at(&root), text);
        assert_eq!(links.len(), 1, "a missing detail target gets no link");
        assert_eq!(links[0].range, range(2, 12, 19));
        assert_eq!(
            links[0].target.as_ref().unwrap().to_file_path().unwrap(),
            root.join("docs/arrows/auth.md")
        );
    }

    #[test]
    fn arrow_doc_references_link_to_existing_files() {
        let (_d, root) = tempdir_with(&[
            "docs/intent/auth/auth-design.md",
            "docs/intent/auth/auth-specs.md",
        ]);
        let text = "# Arrow: auth\n\n## References\n\n### LLD\n- docs/intent/auth/auth-design.md\n\n### EARS\n- `docs/intent/auth/auth-specs.md` — specs\n\n### Tests\n- tests/missing.rs\n- docs/intent\n";
        let links = links_for_arrow_doc(&repo_at(&root), text);
        let got: Vec<(Range, std::path::PathBuf)> = links
            .iter()
            .map(|l| (l.range, l.target.as_ref().unwrap().to_file_path().unwrap()))
            .collect();
        assert_eq!(
            got,
            vec![
                (
                    range(5, 2, 33),
                    root.join("docs/intent/auth/auth-design.md")
                ),
                (range(8, 3, 33), root.join("docs/intent/auth/auth-specs.md")),
            ]
        );
    }

    #[test]
    fn a_path_under_a_variant_heading_is_linked() {
        let (_d, root) = tempdir_with(&["evals/core.json"]);
        let text = "## References\n\n### Tests / Evals\n- evals/core.json\n";
        let links = links_for_arrow_doc(&repo_at(&root), text);
        let got: Vec<(Range, std::path::PathBuf)> = links
            .iter()
            .map(|l| (l.range, l.target.as_ref().unwrap().to_file_path().unwrap()))
            .collect();
        assert_eq!(got, vec![(range(3, 2, 17), root.join("evals/core.json"))]);
    }
}
