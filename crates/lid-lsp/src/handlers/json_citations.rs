//! The handlers on a JSON eval file, where `spec_ids` entries are the
//! citations and `@spec` text inside strings is not.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};

use lid_core::{DocStore, LidRepo};
use tower_lsp::lsp_types::{
    GotoDefinitionResponse, HoverContents, Position, PrepareRenameResponse, Range, TextEdit, Url,
};

use super::{code_action, definition, diagnostics, hover, references, rename, semantic_tokens};

/// Line 1 holds `@spec` text inside a string; lines 5 and 6 hold the
/// `spec_ids` entries, each ID at bytes 9..17.
const EVALS: &str = r#"{
  "prompt": "// @spec AUTH-001 and @spec AUTH-999",
  "assertions": [
    {
      "spec_ids": [
        "AUTH-001",
        "AUTH-777"
      ]
    }
  ]
}
"#;

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: LidRepo,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let files = [
            (
                "docs/arrows/index.yaml",
                "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n    blocks: []\n    blockedBy: []\n",
            ),
            (
                "docs/arrows/auth.md",
                "# Arrow: auth\n\n## References\n\n### EARS\n- docs/intent/auth/auth-specs.md\n",
            ),
            (
                "docs/intent/auth/auth-specs.md",
                "# auth\n\n- [x] **AUTH-001**: ok.\n",
            ),
            ("src/auth.rs", "// @spec AUTH-001\nfn login() {}\n"),
            ("evals/evals.json", EVALS),
        ];
        for (rel, content) in files {
            let path = root.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        let repo = LidRepo::discover(&root).unwrap();
        Self {
            _dir: dir,
            root,
            repo,
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn uri(&self, rel: &str) -> Url {
        Url::from_file_path(self.path(rel)).unwrap()
    }

    fn evals(&self) -> PathBuf {
        self.path("evals/evals.json")
    }
}

fn pos(line: u32, character: u32) -> Position {
    Position { line, character }
}

fn range(line: u32, start: u32, end: u32) -> Range {
    Range {
        start: pos(line, start),
        end: pos(line, end),
    }
}

fn sorted(mut edits: Vec<TextEdit>) -> Vec<(Range, String)> {
    edits.sort_by_key(|e| (e.range.start.line, e.range.start.character));
    edits.into_iter().map(|e| (e.range, e.new_text)).collect()
}

fn rename_edits(
    f: &Fixture,
    path: &Path,
    text: &str,
    at: Position,
) -> Vec<(String, Vec<(Range, String)>)> {
    let edit =
        rename::rename_at_position(&f.repo, &DocStore::new(), path, text, at, "AUTH-101").unwrap();
    let mut out: Vec<(String, Vec<(Range, String)>)> = edit
        .changes
        .unwrap()
        .into_iter()
        .map(|(uri, edits)| {
            let rel = uri
                .to_file_path()
                .unwrap()
                .strip_prefix(&f.root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            (rel, sorted(edits))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[test]
fn the_eval_file_is_scanned_as_a_test() {
    let f = Fixture::new();
    let cited: Vec<(String, usize)> = f
        .repo
        .citations
        .iter()
        .filter(|c| c.file.ends_with("evals.json"))
        .map(|c| (c.id.to_string(), c.line))
        .collect();
    assert_eq!(
        cited,
        vec![("AUTH-001".to_owned(), 6), ("AUTH-777".to_owned(), 7)]
    );
}

#[test]
fn rename_rewrites_spec_ids_entries_and_leaves_spec_text_in_strings() {
    let f = Fixture::new();
    let new = || "AUTH-101".to_owned();
    let expected = vec![
        (
            "docs/intent/auth/auth-specs.md".to_owned(),
            vec![(range(2, 8, 16), new())],
        ),
        (
            "evals/evals.json".to_owned(),
            vec![(range(5, 9, 17), new())],
        ),
        ("src/auth.rs".to_owned(), vec![(range(0, 9, 17), new())]),
    ];
    let spec = f.path("docs/intent/auth/auth-specs.md");
    let spec_text = fs::read_to_string(&spec).unwrap();
    assert_eq!(rename_edits(&f, &spec, &spec_text, pos(2, 10)), expected);
    assert_eq!(rename_edits(&f, &f.evals(), EVALS, pos(5, 12)), expected);
}

#[test]
fn prepare_rename_covers_the_entry_and_refuses_spec_text_in_strings() {
    let f = Fixture::new();
    match rename::prepare_rename_at_position(&f.evals(), EVALS, pos(5, 9)) {
        Some(PrepareRenameResponse::Range(r)) => assert_eq!(r, range(5, 9, 17)),
        other => panic!("{other:?}"),
    }
    assert!(rename::prepare_rename_at_position(&f.evals(), EVALS, pos(1, 20)).is_none());
}

#[test]
fn references_include_the_entry_range() {
    let f = Fixture::new();
    let spec = f.path("docs/intent/auth/auth-specs.md");
    let spec_text = fs::read_to_string(&spec).unwrap();
    let locations = references::references_at_position(
        &f.repo,
        &DocStore::new(),
        &spec,
        &spec_text,
        pos(2, 10),
        false,
    )
    .unwrap();
    let json: Vec<Range> = locations
        .iter()
        .filter(|l| l.uri == f.uri("evals/evals.json"))
        .map(|l| l.range)
        .collect();
    assert_eq!(json, vec![range(5, 9, 17)]);
}

#[test]
fn references_start_from_an_entry_and_not_from_spec_text_in_strings() {
    let f = Fixture::new();
    let store = DocStore::new();
    let locations =
        references::references_at_position(&f.repo, &store, &f.evals(), EVALS, pos(5, 12), true)
            .unwrap();
    let mut got: Vec<(String, Range)> = locations
        .iter()
        .map(|l| {
            let rel = l.uri.to_file_path().unwrap();
            let rel = rel
                .strip_prefix(&f.root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            (rel, l.range)
        })
        .collect();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        got,
        vec![
            ("docs/intent/auth/auth-specs.md".to_owned(), range(2, 8, 16)),
            ("evals/evals.json".to_owned(), range(5, 9, 17)),
            ("src/auth.rs".to_owned(), range(0, 9, 17)),
        ]
    );
    assert!(
        references::references_at_position(&f.repo, &store, &f.evals(), EVALS, pos(1, 20), true)
            .is_none()
    );
}

#[test]
fn diagnostics_flag_undefined_entries_only() {
    let f = Fixture::new();
    let diags = diagnostics::diagnostics_for_buffer(&f.repo, &f.evals(), EVALS);
    let got: Vec<(Range, String, String)> = diags
        .iter()
        .map(|d| {
            let code = match &d.code {
                Some(tower_lsp::lsp_types::NumberOrString::String(s)) => s.clone(),
                other => panic!("{other:?}"),
            };
            (d.range, code, d.message.clone())
        })
        .collect();
    assert_eq!(
        got,
        vec![(
            range(6, 9, 17),
            "reverse-orphan".to_owned(),
            "`AUTH-777` is cited here but is not defined in any spec file\nFix: either add \
             `AUTH-777` to a spec file, delete the citation, or alias it to an existing spec"
                .to_owned()
        )]
    );

    let actions = code_action::code_actions(
        &f.repo,
        &DocStore::new(),
        &f.uri("evals/evals.json"),
        EVALS,
        &diags,
    );
    let titles: Vec<String> = actions
        .iter()
        .map(|a| {
            let tower_lsp::lsp_types::CodeActionOrCommand::CodeAction(a) = a else {
                panic!("{a:?}");
            };
            a.title.clone()
        })
        .collect();
    assert_eq!(
        titles,
        vec!["Add AUTH-777 to docs/intent/auth/auth-specs.md".to_owned()]
    );
}

#[test]
fn hover_and_definition_resolve_an_entry() {
    let f = Fixture::new();
    let hover = hover::hover_at_position(&f.repo, &f.evals(), EVALS, pos(5, 12)).unwrap();
    assert_eq!(hover.range, Some(range(5, 9, 17)));
    let HoverContents::Markup(body) = hover.contents else {
        panic!("{:?}", hover.contents);
    };
    assert!(body.value.contains("AUTH-001"), "{}", body.value);
    assert!(hover::hover_at_position(&f.repo, &f.evals(), EVALS, pos(1, 20)).is_none());

    match definition::definition_at_position(&f.repo, &f.evals(), EVALS, pos(5, 12)) {
        Some(GotoDefinitionResponse::Scalar(loc)) => {
            assert_eq!(loc.uri, f.uri("docs/intent/auth/auth-specs.md"));
            assert_eq!(loc.range.start.line, 2);
        }
        other => panic!("{other:?}"),
    }
    assert!(definition::definition_at_position(&f.repo, &f.evals(), EVALS, pos(1, 20)).is_none());
}

#[test]
fn semantic_tokens_mark_each_entry_and_nothing_else() {
    let f = Fixture::new();
    let tokens = semantic_tokens::full(&f.evals(), EVALS, false);
    let mut line = 0;
    let mut start = 0;
    let mut got = Vec::new();
    for t in tokens.data {
        if t.delta_line > 0 {
            line += t.delta_line;
            start = 0;
        }
        start += t.delta_start;
        got.push((line, start, t.length, t.token_type));
    }
    assert_eq!(got, vec![(5, 9, 8, 1), (6, 9, 8, 1)]);
}
