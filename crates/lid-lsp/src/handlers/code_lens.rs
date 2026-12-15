//! `textDocument/codeLens`: citation counts above each spec line.
//!
//! Each spec line in a `*-specs.md` buffer gets a lens on its ID such as
//! `3 citations · 1 test`, or `no citations`. Only code and test citations
//! count, as in `lidc check` coverage, so a spec mentioned only in prose
//! reads as uncovered. Clicking the lens opens exactly those citations
//! through `editor.action.showReferences` with arguments
//! `[spec-file uri, ID start, [Location…]]` in LSP JSON. LSP4IJ handles that
//! command natively; the VS Code extension maps it to a command that
//! converts the arguments.
//!
//! Positions come from the buffer, counts from the repo snapshot, so lenses
//! stay on their lines while the file is edited.

use std::collections::HashMap;

use super::position::byte_range_to_lsp_range;
use super::references::file_line_location;
use lid_core::LidRepo;
use lid_core::SpecId;
use lid_core::model::{CitationKind, SpecCitation};
use lid_core::parse::markdown::spec_line_matches;
use tower_lsp::lsp_types::{CodeLens, Command, Location, Url};

/// The command a lens runs; LSP4IJ registers an action with this ID.
pub const SHOW_REFERENCES: &str = "editor.action.showReferences";

/// One lens per spec line in `text`, the buffer of the spec file at `uri`.
#[must_use]
pub fn code_lenses(repo: &LidRepo, uri: &Url, text: &str) -> Vec<CodeLens> {
    let mut by_id: HashMap<&SpecId, Vec<&SpecCitation>> = HashMap::new();
    for c in repo
        .citations
        .iter()
        .filter(|c| c.kind.is_source_reference())
    {
        by_id.entry(&c.id).or_default().push(c);
    }

    let lines: Vec<&str> = text.lines().collect();
    spec_line_matches(text)
        .filter_map(|(line_idx, m)| {
            let line = lines.get(line_idx)?;
            let range =
                byte_range_to_lsp_range(u32::try_from(line_idx).ok()?, line, &m.id_byte_range);
            // Count what the click will open, so the title and the list agree.
            let cited: Vec<(Location, CitationKind)> = by_id
                .get(&m.id)
                .into_iter()
                .flatten()
                .filter_map(|c| Some((file_line_location(&c.file, c.line)?, c.kind)))
                .collect();
            let tests = cited
                .iter()
                .filter(|(_, k)| *k == CitationKind::Test)
                .count();
            let title = lens_title(cited.len(), tests);
            let locations: Vec<Location> = cited.into_iter().map(|(l, _)| l).collect();
            let arguments = vec![
                serde_json::json!(uri),
                serde_json::json!(range.start),
                serde_json::json!(locations),
            ];
            Some(CodeLens {
                range,
                command: Some(Command {
                    title,
                    command: SHOW_REFERENCES.to_owned(),
                    arguments: Some(arguments),
                }),
                data: None,
            })
        })
        .collect()
}

/// `N citation(s) · M test(s)`, or `no citations` when N is 0. The test
/// count is always shown: a spec needs a test citation to be covered.
fn lens_title(citations: usize, tests: usize) -> String {
    if citations == 0 {
        return "no citations".to_owned();
    }
    let plural = |n: usize, word: &str| {
        if n == 1 {
            format!("1 {word}")
        } else {
            format!("{n} {word}s")
        }
    };
    format!(
        "{} · {}",
        plural(citations, "citation"),
        plural(tests, "test")
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use lid_core::{ArrowIndex, Unmapped};

    use super::*;

    fn root() -> PathBuf {
        PathBuf::from("/repo")
    }

    fn repo(citations: Vec<SpecCitation>) -> LidRepo {
        LidRepo {
            root_hld: None,
            skipped: Vec::new(),
            root: root(),
            index: ArrowIndex {
                problems: Vec::new(),
                settings: lid_core::model::Settings::default(),
                schema_version: 1,
                last_updated: None,
                taxonomy: BTreeMap::new(),
                arrows: BTreeMap::new(),
                unmapped: Unmapped::default(),
            },
            specs: vec![],
            llds: vec![],
            arrow_docs: vec![],
            citations,
            decision_docs: vec![],
        }
    }

    fn cite(id: &str, rel: &str, kind: CitationKind) -> SpecCitation {
        SpecCitation {
            id: SpecId::parse(id).unwrap(),
            file: root().join(rel),
            line: 1,
            kind,
        }
    }

    fn uri() -> Url {
        Url::from_file_path(root().join("docs/intent/auth/auth-specs.md")).unwrap()
    }

    fn titles(lenses: &[CodeLens]) -> Vec<(u32, String)> {
        lenses
            .iter()
            .map(|l| {
                (
                    l.range.start.line,
                    l.command.as_ref().unwrap().title.clone(),
                )
            })
            .collect()
    }

    fn locations(lens: &CodeLens) -> Vec<String> {
        let args = lens.command.as_ref().unwrap().arguments.as_ref().unwrap();
        let locs: Vec<Location> = serde_json::from_value(args[2].clone()).unwrap();
        locs.into_iter().map(|l| l.uri.path().to_owned()).collect()
    }

    const TEXT: &str = "# auth\n\n- [x] **AUTH-001**: a\n- [ ] **AUTH-002**: b\n";

    #[test]
    fn counts_code_and_test_citations_and_lists_them() {
        let r = repo(vec![
            cite("AUTH-001", "src/a.rs", CitationKind::Code),
            cite("AUTH-001", "src/b.rs", CitationKind::Code),
            cite("AUTH-001", "tests/a_test.rs", CitationKind::Test),
        ]);
        let lenses = code_lenses(&r, &uri(), TEXT);
        assert_eq!(
            titles(&lenses),
            vec![
                (2, "3 citations · 1 test".to_owned()),
                (3, "no citations".to_owned())
            ]
        );
        let cmd = lenses[0].command.as_ref().unwrap();
        assert_eq!(cmd.command, "editor.action.showReferences");
        let args = cmd.arguments.as_ref().unwrap();
        assert_eq!(args[0], serde_json::json!(uri().as_str()));
        assert_eq!(args[1], serde_json::json!({"line": 2, "character": 8}));
        assert_eq!(
            locations(&lenses[0]),
            vec!["/repo/src/a.rs", "/repo/src/b.rs", "/repo/tests/a_test.rs"]
        );
        assert_eq!(locations(&lenses[1]), Vec::<String>::new());
    }

    #[test]
    fn mentions_in_docs_and_specs_do_not_count() {
        let r = repo(vec![
            cite("AUTH-001", "docs/notes.md", CitationKind::Other),
            cite("AUTH-001", "docs/intent/x/x-specs.md", CitationKind::Spec),
        ]);
        let lenses = code_lenses(&r, &uri(), TEXT);
        assert_eq!(lenses[0].command.as_ref().unwrap().title, "no citations");
        assert_eq!(locations(&lenses[0]), Vec::<String>::new());
    }

    #[test]
    fn singular_titles() {
        assert_eq!(lens_title(1, 0), "1 citation · 0 tests");
        assert_eq!(lens_title(1, 1), "1 citation · 1 test");
        assert_eq!(lens_title(5, 2), "5 citations · 2 tests");
        assert_eq!(lens_title(0, 0), "no citations");
    }

    #[test]
    fn fenced_examples_and_prose_get_no_lens() {
        let text = "# auth\n\nprose AUTH-001\n\n```\n- [x] **AUTH-009**: example\n```\n";
        assert_eq!(code_lenses(&repo(vec![]), &uri(), text), Vec::new());
    }

    #[test]
    fn range_follows_the_buffer_not_the_snapshot() {
        // Lines added above the spec since the last save move the lens with it,
        // and its range is the ID in UTF-16 columns.
        let text = "# auth\n\nnew line é\nanother\n\n- [x] **AUTH-001**: café — a\n";
        let lenses = code_lenses(&repo(vec![]), &uri(), text);
        assert_eq!(lenses.len(), 1);
        let r = lenses[0].range;
        assert_eq!(
            (r.start.line, r.start.character, r.end.character),
            (5, 8, 16)
        );
    }

    #[test]
    fn shared_fixture_auth_specs() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../extensions/test-fixtures/lid-project")
            .canonicalize()
            .unwrap();
        let repo = LidRepo::discover(&root).unwrap();
        let path = root.join("docs/intent/auth/auth-specs.md");
        let text = std::fs::read_to_string(&path).unwrap();
        let lenses = code_lenses(&repo, &Url::from_file_path(&path).unwrap(), &text);
        let got = titles(&lenses);
        assert!(
            got.contains(&(5, "5 citations · 1 test".to_owned())),
            "{got:?}"
        );
        assert!(
            got.contains(&(6, "2 citations · 0 tests".to_owned())),
            "{got:?}"
        );
        assert!(got.contains(&(7, "no citations".to_owned())), "{got:?}");
        assert!(got.contains(&(8, "no citations".to_owned())), "{got:?}");
    }
}
