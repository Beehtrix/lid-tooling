//! `textDocument/codeAction`: quick fixes for the diagnostics this server
//! publishes.
//!
//! - `reverse-orphan` (`@spec AUTH-999` names no spec): "Add AUTH-999 to
//!   `<spec file>`" appends an open spec line to each file whose prefix owns
//!   the ID (see [`LidRepo::spec_files_owning`]).
//! - `spec-status-counts` (an open or deferred spec that has citations):
//!   "Mark AUTH-002 implemented".
//! - `coverage` (an implemented spec with no test citation): "Mark AUTH-004
//!   open", only when no code or test cites it at all; a spec cited from
//!   code is implemented, and marking it open would only trade this warning
//!   for a `spec-status-counts` one.
//!
//! Which marker each finding gets is [`lid_core::fix::target_status`], the
//! rule `lidc fix` and `lid_fix` use too.
//!
//! Actions are driven by the diagnostics the client sends back, each
//! re-checked against the current buffer line so a stale diagnostic yields
//! nothing. Every action carries a `WorkspaceEdit` built with the same
//! `lid_core` line rendering MCP uses. Files are read buffer-first, as in
//! rename, because the client applies the edit to its buffers.

use std::collections::HashMap;
use std::path::Path;

use super::position::{byte_range_to_lsp_range, byte_to_utf16, utf16_to_byte};
use super::rename::read_path;
use lid_core::fix;
use lid_core::model::SpecStatus;
use lid_core::parse::markdown::{
    append_spec_line_edit, raised_next_line, render_spec_line, spec_line_matches, status_marker,
};
use lid_core::parse::source::find_citations_in_text;
use lid_core::{CheckId, DocStore, LidRepo, SpecId};
use tower_lsp::lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, Diagnostic, NumberOrString, Position, Range,
    TextEdit, Url, WorkspaceEdit,
};

/// Text of a spec line added by the quick fix. A spec line needs some text
/// after `**ID**: ` to parse, or the diagnostic would not clear.
pub const PLACEHOLDER: &str = "TODO: describe the requirement";

/// Quick fixes for the `lid-lsp` diagnostics in `diagnostics`, which the
/// client reported for the document at `uri` whose buffer is `text`.
#[must_use]
pub fn code_actions(
    repo: &LidRepo,
    store: &DocStore,
    uri: &Url,
    text: &str,
    diagnostics: &[Diagnostic],
) -> Vec<CodeActionOrCommand> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for diag in diagnostics {
        if diag.source.as_deref() != Some(env!("CARGO_PKG_NAME")) {
            continue;
        }
        let Some(NumberOrString::String(code)) = &diag.code else {
            continue;
        };
        let line_idx = diag.range.start.line;
        let Some((idx, line)) = usize::try_from(line_idx)
            .ok()
            .and_then(|i| lines.get(i).map(|l| (i, *l)))
        else {
            continue;
        };
        let byte = utf16_to_byte(line, diag.range.start.character);
        match code.as_str() {
            "reverse-orphan" => out.extend(add_spec_actions(
                repo,
                store,
                Path::new(uri.path()),
                text,
                (idx, byte),
                diag,
            )),
            "spec-status-counts" | "coverage" => {
                let Ok(check) = code.parse::<CheckId>() else {
                    continue;
                };
                out.extend(mark_action(repo, text, uri, line_idx, byte, diag, check));
            }
            _ => {}
        }
    }
    // The same ID cited twice on a selected line sends two diagnostics.
    let mut seen = std::collections::HashSet::new();
    out.retain(|a| match a {
        CodeActionOrCommand::CodeAction(a) => seen.insert(a.title.clone()),
        CodeActionOrCommand::Command(_) => true,
    });
    out
}

/// Whether code or tests cite the spec defined on line `line_idx` of `text`.
fn cited_from_source(repo: &LidRepo, text: &str, line_idx: u32) -> bool {
    let Ok(idx) = usize::try_from(line_idx) else {
        return false;
    };
    spec_line_matches(text)
        .find(|(i, _)| *i == idx)
        .is_some_and(|(_, m)| {
            repo.citations
                .iter()
                .any(|c| c.id == m.id && c.kind.is_source_reference())
        })
}

/// "Add ID to <file>" for each file that owns the unknown ID cited at
/// `(line, byte)` of `text`. None when the ID is now defined or no file
/// owns it.
fn add_spec_actions(
    repo: &LidRepo,
    store: &DocStore,
    path: &Path,
    text: &str,
    (line, byte): (usize, usize),
    diag: &Diagnostic,
) -> Vec<CodeActionOrCommand> {
    let Some(cited) = find_citations_in_text(path, text)
        .into_iter()
        .find(|c| c.line == line && c.byte_range.contains(&byte))
    else {
        return Vec::new();
    };
    let id = cited.id;
    if repo.specs.iter().flat_map(|f| &f.specs).any(|s| s.id == id) {
        return Vec::new();
    }
    let owners = repo.spec_files_owning(&id);
    let preferred = owners.len() == 1;
    // The repo reloads on save, not on edit: an owner whose buffer already
    // defines the ID has had the fix applied, and another append duplicates it.
    let buffers: Vec<_> = owners
        .into_iter()
        .filter_map(|f| Some((f, read_path(store, &f.path)?)))
        .collect();
    if buffers
        .iter()
        .any(|(_, (_, content))| spec_line_matches(content).any(|(_, m)| m.id == id))
    {
        return Vec::new();
    }
    buffers
        .into_iter()
        .filter_map(|(file, (target, content))| {
            let edits = append_edits(&content, &id)?;
            let rel = file
                .path
                .strip_prefix(&repo.root)
                .unwrap_or(&file.path)
                .to_string_lossy()
                .replace('\\', "/");
            Some(quick_fix(
                format!("Add {id} to {rel}"),
                diag,
                target,
                edits,
                preferred,
            ))
        })
        .collect()
}

/// The edits appending an open `id` line to a spec file's current `content`
/// and, as `lid_add_spec` does, raising its `next:` mark past `id`. A `next:`
/// that is not a whole number is left for the user to correct.
fn append_edits(content: &str, id: &SpecId) -> Option<Vec<TextEdit>> {
    let (line_idx, new_text) = append_spec_line_edit(
        content,
        &render_spec_line(id, SpecStatus::Open, PLACEHOLDER),
    );
    let line = content.lines().nth(line_idx).unwrap_or("");
    let at = Position {
        line: u32::try_from(line_idx).ok()?,
        character: byte_to_utf16(line, line.len()),
    };
    let mut edits = vec![TextEdit {
        range: Range { start: at, end: at },
        new_text,
    }];
    if let Ok(Some((idx, next_line))) = raised_next_line(content, id) {
        let old = content.lines().nth(idx)?;
        let line = u32::try_from(idx).ok()?;
        edits.push(TextEdit {
            range: byte_range_to_lsp_range(line, old, &(0..old.len())),
            new_text: next_line,
        });
    }
    Some(edits)
}

/// "Mark ID <to>" on the spec line at `line_idx`, when the diagnostic still
/// sits on that line's ID and its status is not already `to`.
fn mark_action(
    repo: &LidRepo,
    text: &str,
    uri: &Url,
    line_idx: u32,
    byte: usize,
    diag: &Diagnostic,
    check: CheckId,
) -> Option<CodeActionOrCommand> {
    let idx = usize::try_from(line_idx).ok()?;
    let (_, m) = spec_line_matches(text).find(|(i, _)| *i == idx)?;
    if !m.id_byte_range.contains(&byte) {
        return None;
    }
    let to = fix::target_status(check, m.status, cited_from_source(repo, text, line_idx))?;
    let line = text.lines().nth(idx)?;
    let edit = TextEdit {
        range: byte_range_to_lsp_range(line_idx, line, &m.marker_byte_range),
        new_text: status_marker(to).to_string(),
    };
    let verb = fix::status_word(to);
    Some(quick_fix(
        format!("Mark {} {verb}", m.id),
        diag,
        uri.clone(),
        vec![edit],
        true,
    ))
}

fn quick_fix(
    title: String,
    diag: &Diagnostic,
    target: Url,
    edits: Vec<TextEdit>,
    preferred: bool,
) -> CodeActionOrCommand {
    CodeActionOrCommand::CodeAction(CodeAction {
        title,
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: Some(vec![diag.clone()]),
        edit: Some(WorkspaceEdit {
            changes: Some(HashMap::from([(target, edits)])),
            ..WorkspaceEdit::default()
        }),
        is_preferred: preferred.then_some(true),
        ..CodeAction::default()
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;

    use lid_core::model::{SpecFile, SpecLine};
    use lid_core::{ArrowIndex, Unmapped};
    use tower_lsp::lsp_types::DiagnosticSeverity;

    use super::*;

    /// A tempdir repo with the given spec files (relative path, frontmatter
    /// prefix, content). Spec lines in each content become the repo's specs.
    fn repo_with(files: &[(&str, Option<&str>, &str)]) -> (tempfile::TempDir, LidRepo) {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let specs = files
            .iter()
            .map(|(rel, prefix, content)| {
                let path = root.join(rel);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, content).unwrap();
                SpecFile {
                    path,
                    specs: spec_line_matches(content)
                        .map(|(i, m)| SpecLine {
                            id: m.id,
                            status: m.status,
                            text: m.text,
                            line: i + 1,
                        })
                        .collect(),
                    implementing_artifacts: vec![],
                    lld: None,
                    prefix: prefix.map(str::to_owned),
                    malformed: vec![],
                }
            })
            .collect();
        let repo = LidRepo {
            root_hld: None,
            skipped: Vec::new(),
            root,
            index: ArrowIndex {
                problems: Vec::new(),
                settings: lid_core::model::Settings::default(),
                schema_version: 2,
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
        (dir, repo)
    }

    fn diag(code: &str, line: u32, start: u32, end: u32) -> Diagnostic {
        Diagnostic {
            range: Range {
                start: Position {
                    line,
                    character: start,
                },
                end: Position {
                    line,
                    character: end,
                },
            },
            severity: Some(DiagnosticSeverity::ERROR),
            code: Some(NumberOrString::String(code.into())),
            source: Some("lid-lsp".into()),
            message: String::new(),
            ..Diagnostic::default()
        }
    }

    fn uri(path: &Path) -> Url {
        Url::from_file_path(path).unwrap()
    }

    /// (title, preferred, target uri, the single edit) of each action.
    fn actions(out: &[CodeActionOrCommand]) -> Vec<(String, bool, Url, TextEdit)> {
        out.iter()
            .map(|a| {
                let CodeActionOrCommand::CodeAction(a) = a else {
                    panic!("expected a code action");
                };
                assert_eq!(a.kind, Some(CodeActionKind::QUICKFIX));
                assert_eq!(a.diagnostics.as_ref().map(Vec::len), Some(1));
                let changes = a.edit.as_ref().unwrap().changes.as_ref().unwrap();
                assert_eq!(changes.len(), 1);
                let (target, edits) = changes.iter().next().unwrap();
                assert_eq!(edits.len(), 1);
                (
                    a.title.clone(),
                    a.is_preferred == Some(true),
                    target.clone(),
                    edits[0].clone(),
                )
            })
            .collect()
    }

    fn at(line: u32, character: u32) -> Range {
        let p = Position { line, character };
        Range { start: p, end: p }
    }

    fn span(line: u32, start: u32, end: u32) -> Range {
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

    const AUTH: &str = "docs/intent/auth/auth-specs.md";
    const AUTH_SPECS: &str = "# auth\n\n- [x] **AUTH-001**: a\n";
    const SRC: &str = "// é — @spec AUTH-999\n";

    fn src_uri(repo: &LidRepo) -> Url {
        uri(&repo.root.join("src/auth.ts"))
    }

    #[test]
    fn unknown_citation_offers_adding_it_to_the_owning_file() {
        let (_d, repo) = repo_with(&[(AUTH, None, AUTH_SPECS)]);
        let out = code_actions(
            &repo,
            &DocStore::new(),
            &src_uri(&repo),
            SRC,
            &[diag("reverse-orphan", 0, 13, 21)],
        );
        let got = actions(&out);
        assert_eq!(got.len(), 1);
        let (title, preferred, target, edit) = &got[0];
        assert_eq!(title, "Add AUTH-999 to docs/intent/auth/auth-specs.md");
        assert!(preferred);
        assert_eq!(target, &uri(&repo.root.join(AUTH)));
        assert_eq!(edit.range, at(3, 0));
        assert_eq!(
            edit.new_text,
            "- [ ] **AUTH-999**: TODO: describe the requirement\n"
        );
    }

    #[test]
    fn adding_past_next_raises_it() {
        let content = "---\nnext: 5\n---\n# auth\n\n- [x] **AUTH-001**: a\n";
        let (_d, repo) = repo_with(&[(AUTH, None, content)]);
        let src = "// @spec AUTH-009\n";
        let out = code_actions(
            &repo,
            &DocStore::new(),
            &src_uri(&repo),
            src,
            &[diag("reverse-orphan", 0, 9, 17)],
        );
        let [CodeActionOrCommand::CodeAction(a)] = out.as_slice() else {
            panic!("expected one code action: {out:?}");
        };
        let changes = a.edit.as_ref().unwrap().changes.as_ref().unwrap();
        let edits = &changes[&uri(&repo.root.join(AUTH))];
        assert_eq!(
            edits,
            &vec![
                TextEdit {
                    range: at(6, 0),
                    new_text: format!("- [ ] **AUTH-009**: {PLACEHOLDER}\n"),
                },
                TextEdit {
                    range: span(1, 0, 7),
                    new_text: "next: 10".into(),
                },
            ]
        );
    }

    #[test]
    fn spec_file_without_trailing_newline_gets_one_first() {
        let (_d, repo) = repo_with(&[(AUTH, None, "# auth\n- [x] **AUTH-001**: café")]);
        let out = code_actions(
            &repo,
            &DocStore::new(),
            &src_uri(&repo),
            SRC,
            &[diag("reverse-orphan", 0, 13, 21)],
        );
        let (_, _, _, edit) = &actions(&out)[0];
        // End of the last line, in UTF-16 columns: "- [x] **AUTH-001**: café" is 24.
        assert_eq!(edit.range, at(1, 24));
        assert!(edit.new_text.starts_with("\n- [ ] **AUTH-999**: "));
    }

    #[test]
    fn unsaved_spec_buffer_is_where_the_line_goes() {
        let (_d, repo) = repo_with(&[(AUTH, None, AUTH_SPECS)]);
        let store = DocStore::new();
        let spec_uri = uri(&repo.root.join(AUTH));
        store.upsert(
            spec_uri.as_str().to_owned(),
            format!("{AUTH_SPECS}- [ ] **AUTH-002**: b\n\nnotes\n"),
            2,
        );
        let out = code_actions(
            &repo,
            &store,
            &src_uri(&repo),
            SRC,
            &[diag("reverse-orphan", 0, 13, 21)],
        );
        let (_, _, target, edit) = &actions(&out)[0];
        assert_eq!(target, &spec_uri);
        assert_eq!(edit.range, at(6, 0));
    }

    #[test]
    fn added_line_in_unsaved_spec_buffer_is_not_offered_again() {
        // didChange does not reload the repo, so the diagnostic outlives the edit.
        let (_d, repo) = repo_with(&[(AUTH, None, AUTH_SPECS)]);
        let store = DocStore::new();
        store.upsert(
            uri(&repo.root.join(AUTH)).as_str().to_owned(),
            format!("{AUTH_SPECS}- [ ] **AUTH-999**: {PLACEHOLDER}\n"),
            2,
        );
        let out = code_actions(
            &repo,
            &store,
            &src_uri(&repo),
            SRC,
            &[diag("reverse-orphan", 0, 13, 21)],
        );
        assert_eq!(actions(&out), vec![]);
    }

    #[test]
    fn spec_status_on_an_uncited_spec_yields_nothing() {
        let (_d, repo) = repo_with(&[(AUTH, None, AUTH_SPECS)]);
        let text = "# auth\n\n- [ ] **AUTH-002**: b\n";
        let out = code_actions(
            &repo,
            &DocStore::new(),
            &uri(&repo.root.join(AUTH)),
            text,
            &[diag("spec-status-counts", 2, 8, 16)],
        );
        assert_eq!(actions(&out), vec![]);
    }

    #[test]
    fn no_owner_means_no_action_and_ties_offer_each_file() {
        let (_d, repo) = repo_with(&[(AUTH, None, AUTH_SPECS)]);
        let src = "// @spec BILL-001\n";
        let out = code_actions(
            &repo,
            &DocStore::new(),
            &src_uri(&repo),
            src,
            &[diag("reverse-orphan", 0, 9, 17)],
        );
        assert_eq!(actions(&out), vec![]);

        let (_d, repo) = repo_with(&[
            (AUTH, None, AUTH_SPECS),
            (
                "docs/intent/login/login-specs.md",
                Some("AUTH"),
                "# login\n",
            ),
        ]);
        let out = code_actions(
            &repo,
            &DocStore::new(),
            &src_uri(&repo),
            SRC,
            &[diag("reverse-orphan", 0, 13, 21)],
        );
        let got = actions(&out);
        let mut titles: Vec<&str> = got.iter().map(|(t, ..)| t.as_str()).collect();
        titles.sort_unstable();
        assert_eq!(
            titles,
            vec![
                "Add AUTH-999 to docs/intent/auth/auth-specs.md",
                "Add AUTH-999 to docs/intent/login/login-specs.md"
            ]
        );
        assert!(got.iter().all(|(_, preferred, ..)| !preferred));
    }

    #[test]
    fn spec_status_marks_open_and_deferred_specs_implemented() {
        let (_d, mut repo) = repo_with(&[(AUTH, None, AUTH_SPECS)]);
        repo.citations.push(lid_core::model::SpecCitation {
            id: SpecId::parse("AUTH-002").unwrap(),
            file: repo.root.join("tests/auth.rs"),
            line: 1,
            kind: lid_core::model::CitationKind::Test,
        });
        let spec_uri = uri(&repo.root.join(AUTH));
        for text in [
            "# auth\n\n- [ ] **AUTH-002**: b — é\n",
            "# auth\n\n- [D] **AUTH-002**: b\n",
        ] {
            let out = code_actions(
                &repo,
                &DocStore::new(),
                &spec_uri,
                text,
                &[diag("spec-status-counts", 2, 8, 16)],
            );
            assert_eq!(
                actions(&out),
                vec![(
                    "Mark AUTH-002 implemented".to_owned(),
                    true,
                    spec_uri.clone(),
                    TextEdit {
                        range: span(2, 3, 4),
                        new_text: "x".into()
                    }
                )]
            );
        }
    }

    #[test]
    fn spec_status_counts_on_an_uncited_or_implemented_spec_offers_nothing() {
        let (_d, mut repo) = repo_with(&[(AUTH, None, AUTH_SPECS)]);
        let spec_uri = uri(&repo.root.join(AUTH));
        let store = DocStore::new();
        let none = |repo: &LidRepo, text: &str| {
            let out = code_actions(
                repo,
                &store,
                &spec_uri,
                text,
                &[diag("spec-status-counts", 2, 8, 16)],
            );
            assert_eq!(actions(&out), vec![], "{text:?}");
        };
        // No citation supports marking it implemented.
        none(&repo, "# auth\n\n- [ ] **AUTH-002**: b\n");
        none(&repo, "# auth\n\n- [D] **AUTH-002**: b\n");
        // Cited, but already implemented.
        repo.citations.push(lid_core::model::SpecCitation {
            id: SpecId::parse("AUTH-002").unwrap(),
            file: repo.root.join("tests/auth.rs"),
            line: 1,
            kind: lid_core::model::CitationKind::Test,
        });
        none(&repo, "# auth\n\n- [x] **AUTH-002**: b\n");
    }

    #[test]
    fn coverage_marks_an_implemented_spec_open() {
        let (_d, repo) = repo_with(&[(AUTH, None, AUTH_SPECS)]);
        let spec_uri = uri(&repo.root.join(AUTH));
        let out = code_actions(
            &repo,
            &DocStore::new(),
            &spec_uri,
            AUTH_SPECS,
            &[diag("coverage", 2, 8, 16)],
        );
        let got = actions(&out);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, "Mark AUTH-001 open");
        assert_eq!(got[0].3.range, span(2, 3, 4));
        assert_eq!(got[0].3.new_text, " ");
    }

    #[test]
    fn coverage_on_a_spec_cited_from_code_offers_no_open_fix() {
        let (_d, mut repo) = repo_with(&[(AUTH, None, AUTH_SPECS)]);
        repo.citations.push(lid_core::model::SpecCitation {
            id: SpecId::parse("AUTH-001").unwrap(),
            file: repo.root.join("src/auth.rs"),
            line: 1,
            kind: lid_core::model::CitationKind::Code,
        });
        let spec_uri = uri(&repo.root.join(AUTH));
        let out = code_actions(
            &repo,
            &DocStore::new(),
            &spec_uri,
            AUTH_SPECS,
            &[diag("coverage", 2, 8, 16)],
        );
        assert_eq!(actions(&out), vec![]);
    }

    #[test]
    fn coverage_on_a_spec_mentioned_only_in_docs_still_offers_the_open_fix() {
        let (_d, mut repo) = repo_with(&[(AUTH, None, AUTH_SPECS)]);
        repo.citations.push(lid_core::model::SpecCitation {
            id: SpecId::parse("AUTH-001").unwrap(),
            file: repo.root.join("docs/notes.md"),
            line: 1,
            kind: lid_core::model::CitationKind::Other,
        });
        let spec_uri = uri(&repo.root.join(AUTH));
        let out = code_actions(
            &repo,
            &DocStore::new(),
            &spec_uri,
            AUTH_SPECS,
            &[diag("coverage", 2, 8, 16)],
        );
        let got = actions(&out);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].0, "Mark AUTH-001 open");
    }

    #[test]
    fn stale_or_foreign_diagnostics_yield_nothing() {
        let (_d, repo) = repo_with(&[(AUTH, None, AUTH_SPECS)]);
        let spec_uri = uri(&repo.root.join(AUTH));
        let store = DocStore::new();
        let none = |text: &str, d: Diagnostic| {
            assert_eq!(
                actions(&code_actions(&repo, &store, &spec_uri, text, &[d])),
                vec![]
            );
        };
        // Line no longer holds a spec.
        none("# auth\n\nprose now\n", diag("coverage", 2, 8, 16));
        // Already fixed: the status is the target one.
        none(
            "# auth\n\n- [ ] **AUTH-001**: a\n",
            diag("coverage", 2, 8, 16),
        );
        // Diagnostic off the ID.
        none(AUTH_SPECS, diag("coverage", 2, 20, 21));
        // Line past the end of the buffer.
        none(AUTH_SPECS, diag("coverage", 9, 8, 16));
        // Another tool's diagnostic.
        let mut foreign = diag("coverage", 2, 8, 16);
        foreign.source = Some("other".into());
        none(AUTH_SPECS, foreign);
        // A code this server does not fix.
        none(AUTH_SPECS, diag("unknown-code", 2, 8, 16));
        // A citation whose ID has since been defined.
        let mut defined = repo.clone();
        defined.specs[0].specs[0].id = SpecId::parse("AUTH-999").unwrap();
        let out = code_actions(
            &defined,
            &store,
            &src_uri(&repo),
            SRC,
            &[diag("reverse-orphan", 0, 13, 21)],
        );
        assert_eq!(actions(&out), vec![]);
    }

    #[test]
    fn duplicate_diagnostics_give_one_action() {
        let (_d, repo) = repo_with(&[(AUTH, None, AUTH_SPECS)]);
        let src = "// @spec AUTH-999, AUTH-999\n";
        let out = code_actions(
            &repo,
            &DocStore::new(),
            &src_uri(&repo),
            src,
            &[
                diag("reverse-orphan", 0, 9, 17),
                diag("reverse-orphan", 0, 19, 27),
            ],
        );
        assert_eq!(actions(&out).len(), 1);
    }

    #[test]
    fn spec_line_in_a_fence_is_not_fixed() {
        let (_d, repo) = repo_with(&[(AUTH, None, AUTH_SPECS)]);
        let text = "# auth\n```\n- [x] **AUTH-001**: a\n```\n";
        let out = code_actions(
            &repo,
            &DocStore::new(),
            &uri(&PathBuf::from(&repo.root).join(AUTH)),
            text,
            &[diag("coverage", 2, 8, 16)],
        );
        assert_eq!(actions(&out), vec![]);
    }
}
