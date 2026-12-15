//! `textDocument/references` for spec IDs.
//!
//! When the cursor sits inside a spec ID — a citation in source (`@spec`,
//! or a `spec_ids` entry in JSON) or a `**SPEC-ID**` line in a spec file
//! — return every known location of that spec across the workspace: the
//! definition (when `include_declaration` is set) plus every cited site.
//!
//! Each location covers the spec ID itself, read from the editor's
//! buffer when the file is open and from disk otherwise. All references
//! to one ID then have the same length, so none contains another: LSP4IJ
//! drops a usage whose range strictly contains another usage's range,
//! and it compares offsets without checking that both are in the same
//! file. A line that no longer holds the ID falls back to the whole line.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::position::{byte_range_to_lsp_range, citation_at, line_and_cursor};
use super::rename::read_path;
use lid_core::LidRepo;
use lid_core::SpecId;
use lid_core::parse::markdown::{find_spec_line_match, spec_line_match_at};
use lid_core::parse::source::{TextCitation, find_citations_in_text};
use lid_core::store::DocStore;
use tower_lsp::lsp_types::{Location, Position, Range, Url};

/// Compute the reference list for the spec ID at the given position.
///
/// Returns `None` when the cursor isn't on a spec ID.
pub fn references_at_position(
    repo: &LidRepo,
    store: &DocStore,
    path: &Path,
    text: &str,
    position: Position,
    include_declaration: bool,
) -> Option<Vec<Location>> {
    let id = spec_id_at_cursor(path, text, position)?;

    let mut files = FileCache::new(store);
    let mut locations = Vec::new();
    if include_declaration {
        for spec_file in &repo.specs {
            for line in &spec_file.specs {
                if line.id == id
                    && let Some(loc) = files.id_location(&spec_file.path, line.line, &id)
                {
                    locations.push(loc);
                }
            }
        }
    }
    for citation in &repo.citations {
        if citation.id == id
            && let Some(loc) = files.id_location(&citation.file, citation.line, &id)
        {
            locations.push(loc);
        }
    }
    Some(locations)
}

/// A file's text and the citations in it.
struct ScannedFile {
    text: String,
    citations: Vec<TextCitation>,
}

/// Reads and scans each file at most once while building one reference
/// list.
struct FileCache<'a> {
    store: &'a DocStore,
    files: HashMap<PathBuf, Option<ScannedFile>>,
}

impl<'a> FileCache<'a> {
    fn new(store: &'a DocStore) -> Self {
        Self {
            store,
            files: HashMap::new(),
        }
    }

    /// The range of `id` on 1-based `line` of `path`: the ID in a citation
    /// or in a spec line's `**ID**`. The whole line when the file can't be
    /// read or the line no longer holds the ID.
    fn id_location(&mut self, path: &Path, line: usize, id: &SpecId) -> Option<Location> {
        let store = self.store;
        let file = self.files.entry(path.to_path_buf()).or_insert_with(|| {
            read_path(store, path).map(|(_, text)| ScannedFile {
                citations: find_citations_in_text(path, &text),
                text,
            })
        });
        let idx = line.checked_sub(1)?;
        let found = file.as_ref().and_then(|f| {
            let l = f.text.lines().nth(idx)?;
            let bytes = f
                .citations
                .iter()
                .find(|c| c.line == idx && &c.id == id)
                .map(|c| c.byte_range.clone())
                .or_else(|| {
                    find_spec_line_match(l)
                        .filter(|m| &m.id == id)
                        .map(|m| m.id_byte_range)
                })?;
            Some(byte_range_to_lsp_range(
                u32::try_from(idx).unwrap_or(u32::MAX),
                l,
                &bytes,
            ))
        });
        match found {
            Some(range) => Some(Location {
                uri: Url::from_file_path(path).ok()?,
                range,
            }),
            None => file_line_location(path, line),
        }
    }
}

/// Locate the spec ID at the cursor — either inside a citation or inside
/// the `**ID**` span of a spec-file line. Returns `None` when neither
/// applies.
pub(crate) fn spec_id_at_cursor(path: &Path, text: &str, position: Position) -> Option<SpecId> {
    if let Some((_, c)) = citation_at(path, text, position) {
        return Some(c.id);
    }
    let (_, cursor_byte) = line_and_cursor(text, position)?;
    if let Some(m) = spec_line_match_at(text, usize::try_from(position.line).ok()?)
        && m.id_byte_range.start <= cursor_byte
        && cursor_byte <= m.id_byte_range.end
    {
        return Some(m.id);
    }
    None
}

pub(crate) fn file_line_location(path: &std::path::Path, line: usize) -> Option<Location> {
    let uri = Url::from_file_path(path).ok()?;
    let target = u32::try_from(line.saturating_sub(1)).unwrap_or(0);
    Some(Location {
        uri,
        range: Range {
            start: Position {
                line: target,
                character: 0,
            },
            end: Position {
                line: target.saturating_add(1),
                character: 0,
            },
        },
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use lid_core::model::{CitationKind, SpecCitation, SpecFile, SpecLine, SpecStatus};
    use lid_core::{ArrowIndex, Unmapped};

    use super::*;

    fn root() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from("C:\\repo")
        } else {
            PathBuf::from("/repo")
        }
    }

    fn make_repo(spec_ids: &[&str], citations: Vec<SpecCitation>) -> LidRepo {
        let root = root();
        let specs = if spec_ids.is_empty() {
            vec![]
        } else {
            vec![SpecFile {
                path: root.join("docs/specs/auth-specs.md"),
                specs: spec_ids
                    .iter()
                    .enumerate()
                    .map(|(i, id)| SpecLine {
                        id: SpecId::parse(id).unwrap(),
                        status: SpecStatus::Implemented,
                        text: "stub".into(),
                        line: i + 1,
                    })
                    .collect(),
                implementing_artifacts: vec![],
                lld: None,
                prefix: None,
                malformed: vec![],
            }]
        };
        LidRepo {
            root_hld: None,
            skipped: Vec::new(),
            root,
            index: ArrowIndex {
                problems: Vec::new(),
                settings: lid_core::model::Settings::default(),
                schema_version: 1,
                last_updated: None,
                taxonomy: BTreeMap::new(),
                arrows: BTreeMap::new(),
                unmapped: Unmapped::default(),
            },
            specs,
            llds: vec![],
            arrow_docs: vec![],
            citations,
            decision_docs: vec![],
        }
    }

    fn citation(id: &str, rel: &str, line: usize) -> SpecCitation {
        SpecCitation {
            id: SpecId::parse(id).unwrap(),
            file: root().join(rel),
            line,
            kind: CitationKind::Code,
        }
    }

    fn position(line: u32, character: u32) -> Position {
        Position { line, character }
    }

    /// A repo on disk: `docs/auth-specs.md` defines AUTH-001 on line 2,
    /// `src/a.rs` cites it in a list, `src/b.ts` cites it alone.
    fn repo_on_disk() -> (tempfile::TempDir, LidRepo) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let write = |rel: &str, text: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        write(
            "docs/auth-specs.md",
            "# Auth\n- [x] **AUTH-001**: café — login\n",
        );
        write("src/a.rs", "// é @spec AUTH-001, AUTH-002\nfn a() {}\n");
        write("src/b.ts", "// @spec AUTH-001\n");
        let mut repo = make_repo(&[], vec![]);
        repo.root.clone_from(&root);
        repo.specs = vec![SpecFile {
            path: root.join("docs/auth-specs.md"),
            specs: vec![SpecLine {
                id: SpecId::parse("AUTH-001").unwrap(),
                status: SpecStatus::Implemented,
                text: "login".into(),
                line: 2,
            }],
            implementing_artifacts: vec![],
            lld: None,
            prefix: None,
            malformed: vec![],
        }];
        repo.citations = vec![
            SpecCitation {
                id: SpecId::parse("AUTH-001").unwrap(),
                file: root.join("src/a.rs"),
                line: 1,
                kind: CitationKind::Code,
            },
            SpecCitation {
                id: SpecId::parse("AUTH-001").unwrap(),
                file: root.join("src/b.ts"),
                line: 1,
                kind: CitationKind::Code,
            },
        ];
        (dir, repo)
    }

    fn span(loc: &Location) -> (u32, u32, u32) {
        assert_eq!(loc.range.start.line, loc.range.end.line, "{loc:?}");
        (
            loc.range.start.line,
            loc.range.start.character,
            loc.range.end.character,
        )
    }

    fn by_file(locs: &[Location]) -> BTreeMap<String, (u32, u32, u32)> {
        locs.iter()
            .map(|l| (l.uri.path().rsplit('/').next().unwrap().to_owned(), span(l)))
            .collect()
    }

    #[test]
    fn every_location_covers_exactly_the_id() {
        let (_dir, repo) = repo_on_disk();
        let locs = references_at_position(
            &repo,
            &DocStore::new(),
            Path::new("src/x.rs"),
            "// @spec AUTH-001\n",
            position(0, 12),
            true,
        )
        .unwrap();
        let got = by_file(&locs);
        // UTF-16 columns: `é` before the citation counts as one unit.
        assert_eq!(got["a.rs"], (0, 11, 19));
        assert_eq!(got["b.ts"], (0, 9, 17));
        assert_eq!(got["auth-specs.md"], (1, 8, 16));
        // Same length everywhere, so no range contains another.
        assert!(
            locs.iter()
                .all(|l| l.range.end.character - l.range.start.character == 8)
        );
    }

    #[test]
    fn an_open_buffer_wins_over_the_file_on_disk() {
        let (dir, repo) = repo_on_disk();
        let store = DocStore::new();
        let uri = Url::from_file_path(dir.path().join("src/b.ts")).unwrap();
        store.upsert(uri.as_str(), "/* x */ // @spec AUTH-001\n".into(), 2);
        let locs = references_at_position(
            &repo,
            &store,
            Path::new("src/x.rs"),
            "// @spec AUTH-001\n",
            position(0, 12),
            false,
        )
        .unwrap();
        assert_eq!(by_file(&locs)["b.ts"], (0, 17, 25));
    }

    #[test]
    fn a_second_id_on_a_shared_line_gets_its_own_range() {
        let (dir, mut repo) = repo_on_disk();
        repo.citations.push(SpecCitation {
            id: SpecId::parse("AUTH-002").unwrap(),
            file: dir.path().join("src/a.rs"),
            line: 1,
            kind: CitationKind::Code,
        });
        let locs = references_at_position(
            &repo,
            &DocStore::new(),
            Path::new("src/x.rs"),
            "// @spec AUTH-002\n",
            position(0, 12),
            false,
        )
        .unwrap();
        // The text before the second ID is 21 UTF-16 units: "é" counts as one.
        assert_eq!(by_file(&locs)["a.rs"], (0, 21, 29));
    }

    #[test]
    fn a_line_that_lost_the_id_falls_back_to_the_whole_line() {
        let (dir, repo) = repo_on_disk();
        std::fs::write(dir.path().join("src/b.ts"), "// nothing here\n").unwrap();
        let locs = references_at_position(
            &repo,
            &DocStore::new(),
            Path::new("src/x.rs"),
            "// @spec AUTH-001\n",
            position(0, 12),
            false,
        )
        .unwrap();
        let b = locs
            .iter()
            .find(|l| l.uri.path().ends_with("b.ts"))
            .unwrap();
        assert_eq!(
            (b.range.start, b.range.end),
            (position(0, 0), position(1, 0))
        );
    }

    #[test]
    fn cursor_on_citation_returns_all_locations() {
        let repo = make_repo(
            &["AUTH-001"],
            vec![
                citation("AUTH-001", "src/a.rs", 12),
                citation("AUTH-001", "tests/b.rs", 5),
            ],
        );
        let text = "// @spec AUTH-001\n";
        let locs = references_at_position(
            &repo,
            &DocStore::new(),
            Path::new("src/x.rs"),
            text,
            position(0, 12),
            true,
        )
        .unwrap();
        // 1 definition + 2 citations.
        assert_eq!(locs.len(), 3);
    }

    #[test]
    fn cursor_on_definition_returns_all_locations() {
        let repo = make_repo(&["AUTH-001"], vec![citation("AUTH-001", "src/a.rs", 12)]);
        // `**AUTH-001**` starts at byte 8; cursor at byte 10 sits inside.
        let text = "- [x] **AUTH-001**: requirement\n";
        let locs = references_at_position(
            &repo,
            &DocStore::new(),
            Path::new("docs/x-specs.md"),
            text,
            position(0, 10),
            true,
        )
        .unwrap();
        assert_eq!(locs.len(), 2);
    }

    #[test]
    fn include_declaration_false_omits_definition() {
        let repo = make_repo(&["AUTH-001"], vec![citation("AUTH-001", "src/a.rs", 12)]);
        let text = "// @spec AUTH-001\n";
        let locs = references_at_position(
            &repo,
            &DocStore::new(),
            Path::new("src/x.rs"),
            text,
            position(0, 12),
            false,
        )
        .unwrap();
        assert_eq!(locs.len(), 1);
        assert!(locs[0].uri.path().ends_with("src/a.rs"));
    }

    #[test]
    fn cursor_outside_any_spec_id_returns_none() {
        let repo = make_repo(&["AUTH-001"], vec![]);
        let text = "// @spec AUTH-001\n";
        assert!(
            references_at_position(
                &repo,
                &DocStore::new(),
                Path::new("src/x.rs"),
                text,
                position(0, 2),
                true
            )
            .is_none()
        );
    }

    #[test]
    fn unknown_spec_at_cursor_returns_empty_when_no_locations() {
        let repo = make_repo(&["AUTH-001"], vec![]);
        let text = "// @spec UNKNOWN-001\n";
        // The spec ID *is* extractable from the cursor (the regex
        // matches), it just doesn't exist in the repo. So we return
        // Some(empty) — the editor displays "no references found"
        // rather than "feature unavailable".
        let locs = references_at_position(
            &repo,
            &DocStore::new(),
            Path::new("src/x.rs"),
            text,
            position(0, 12),
            true,
        )
        .unwrap();
        assert!(locs.is_empty(), "got {locs:?}");
    }

    #[test]
    fn spec_id_at_cursor_ignores_fenced_spec_line() {
        let text = "```\n- [x] **AUTH-001**: example\n```\n- [x] **AUTH-001**: real\n";
        let path = Path::new("docs/x-specs.md");
        assert!(spec_id_at_cursor(path, text, position(1, 10)).is_none());
        assert!(spec_id_at_cursor(path, text, position(3, 10)).is_some());
    }

    #[test]
    fn spec_id_at_cursor_picks_definition_over_citation_when_both_match() {
        // A spec file line like `- [x] **AUTH-001**: …` — the cursor on
        // the ID should resolve via the definition path, even though
        // the line could theoretically also be scanned for citations.
        let text = "- [x] **AUTH-001**: text\n";
        let id = spec_id_at_cursor(Path::new("docs/x-specs.md"), text, position(0, 10)).unwrap();
        assert_eq!(id.as_str(), "AUTH-001");
    }

    #[test]
    fn citation_after_non_ascii_text_resolves_at_its_utf16_column() {
        let text = "// é @spec AUTH-001\n";
        let id = spec_id_at_cursor(Path::new("src/x.rs"), text, position(0, 11)).unwrap();
        assert_eq!(id.as_str(), "AUTH-001");
        assert!(spec_id_at_cursor(Path::new("src/x.rs"), text, position(0, 10)).is_none());
    }
}
