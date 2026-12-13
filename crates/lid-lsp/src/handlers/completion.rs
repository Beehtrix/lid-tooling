//! `textDocument/completion` for `@spec`, arrow-doc section-heading and new
//! spec-line contexts.
//!
//! Three completion triggers are supported:
//!
//! 1. **`@spec` citation** — triggers after `@spec ` or a comma in a
//!    multi-ID citation; offers every matching spec ID sorted by ID.
//!
//! 2. **Arrow-doc section heading** — triggers when the cursor is on a
//!    `### ` line inside the `## References` block of an arrow doc;
//!    offers the five canonical subsection names (`HLD`, `LLD`, `EARS`,
//!    `Tests`, `Code`). Client-side prefix filtering applies.
//!
//! 3. **New spec line** — triggers after `- [ ] **` (or `[x]`, `[D]`) in a
//!    `docs/intent/**/*-specs.md` file with nothing but `**` or `**:` after
//!    the cursor; offers the next free ID for the file's prefix, numbered
//!    over the whole project and the unsaved buffer, as
//!    `ID**: The system shall `.
//!
//! Outside these contexts the handler returns `None` so the editor falls
//! back to its default completion source.

use super::position::{byte_range_to_lsp_range, line_and_cursor};
use lid_core::LidRepo;
use lid_core::model::{SpecId, SpecLine, SpecStatus};
use lid_core::parse::markdown::{frontmatter_prefix, spec_line_matches};
use lid_core::spec_ids::{infer_file_prefix, next_spec_id};
use tower_lsp::lsp_types::{
    CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit, Documentation,
    InsertTextFormat, MarkupContent, MarkupKind, Position, TextEdit, Url,
};

/// Compute the completion response for the cursor position.
///
/// Returns:
/// * `Some(CompletionResponse::Array(items))` with five section names when the
///   cursor is on a `### ` line inside `## References` of an arrow doc.
/// * `Some(CompletionResponse::Array(items))` with one item, the next free
///   spec ID, after `- [ ] **` on a new spec line in a specs file. It is a
///   snippet when `snippet_support` is true (the client said it accepts
///   them), plain text otherwise.
/// * `Some(CompletionResponse::Array(items))` with matching spec IDs when the
///   cursor is in an `@spec` citation context.
/// * `None` otherwise, so the editor's default completion takes over.
pub fn completions_at_position(
    repo: &LidRepo,
    uri: &str,
    text: &str,
    position: Position,
    snippet_support: bool,
) -> Option<CompletionResponse> {
    let line_idx = usize::try_from(position.line).ok()?;
    let (line, cursor_byte) = line_and_cursor(text, position)?;
    let prefix = &line[..cursor_byte];

    if is_arrow_doc(repo, uri)
        && prefix
            .strip_prefix("### ")
            .is_some_and(|h| h.chars().all(char::is_alphabetic))
        && in_references_block(text, line_idx)
    {
        return Some(CompletionResponse::Array(section_heading_items()));
    }

    if let Some(path) = specs_file_path(repo, uri)
        && let Some(id_start) = new_spec_line_id_start(line, cursor_byte)
    {
        let item = next_id_item(
            repo,
            &path,
            text,
            position.line,
            line,
            id_start,
            snippet_support,
        )?;
        return Some(CompletionResponse::Array(vec![item]));
    }

    let typed_prefix = at_spec_prefix(prefix)?;
    let mut items: Vec<CompletionItem> = repo
        .specs
        .iter()
        .flat_map(|f| f.specs.iter())
        .filter(|s| s.id.as_str().starts_with(typed_prefix))
        .map(make_completion_item)
        .collect();
    items.sort_by(|a, b| a.label.cmp(&b.label));

    Some(CompletionResponse::Array(items))
}

/// Returns `Some(prefix)` when the slice of the line up to the cursor
/// is positioned inside a `@spec ` citation context. The prefix is the
/// chars the user has typed so far (may be empty).
fn at_spec_prefix(prefix_line: &str) -> Option<&str> {
    // Find the rightmost `@spec` token.
    let at_spec_start = prefix_line.rfind("@spec")?;
    let after = &prefix_line[at_spec_start + "@spec".len()..];

    // Require a whitespace separator immediately after `@spec`, unless
    // the keyword sits at the very end of the line (cursor on the
    // space the user is about to type, but `@spec\b`-only would be
    // legitimately `@specification` or similar — bail out).
    let mut chars = after.chars();
    let first = chars.next();
    let is_word_continuation = first.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    if is_word_continuation {
        return None;
    }

    // Everything between `@spec` and the cursor must be valid chars for
    // a comma-separated spec-ID list: whitespace, commas, and spec-ID
    // tokens (uppercase letters, digits, hyphens).
    if !after.chars().all(|c| {
        c.is_whitespace() || c == ',' || c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-'
    }) {
        return None;
    }

    // The typed prefix is the trailing run of spec-ID chars after the
    // last whitespace or comma.
    let trailing = after
        .rsplit(|c: char| c.is_whitespace() || c == ',')
        .next()
        .unwrap_or("");

    Some(trailing)
}

/// The path of `uri` when it is a spec file: `<root>/docs/intent/**/*-specs.md`.
fn specs_file_path(repo: &LidRepo, uri: &str) -> Option<std::path::PathBuf> {
    let path = Url::parse(uri).ok()?.to_file_path().ok()?;
    // `repo.root` is canonical; the client may spell the path through a
    // symlink (`/tmp` vs `/private/tmp` on macOS).
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    let is_specs = path.starts_with(repo.root.join("docs").join("intent"))
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with("-specs.md"));
    is_specs.then_some(path)
}

/// When the cursor sits where a new spec line's ID goes, the byte offset
/// where the ID starts (right after `**`).
///
/// The line up to the cursor must be `- [ ] **`, `- [x] **` or `- [D] **`
/// (or the backticked `` - `[ ]` ** `` forms) followed only by ID characters, and the rest of the line, trimmed, must
/// be empty, `**` or `**:`. Real text after the cursor means an existing
/// spec line is being edited, where a new ID would conflict.
fn new_spec_line_id_start(line: &str, cursor_byte: usize) -> Option<usize> {
    let (before, after) = line.split_at(cursor_byte);
    let rest = [
        "- [ ] **",
        "- [x] **",
        "- [D] **",
        "- `[ ]` **",
        "- `[x]` **",
        "- `[D]` **",
    ]
    .iter()
    .find_map(|marker| before.strip_prefix(marker))?;
    if !rest
        .bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-')
    {
        return None;
    }
    matches!(after.trim(), "" | "**" | "**:").then(|| before.len() - rest.len())
}

/// The completion item for the next free ID in the spec file at `path`.
///
/// IDs in use are the whole project's, plus the open buffer's: the repo
/// snapshot is reloaded only on save, and a line typed since must not be
/// offered again. The edit replaces from `id_start` to the end of the line,
/// so typed ID characters and a trailing `**` / `**:` are not duplicated.
fn next_id_item(
    repo: &LidRepo,
    path: &std::path::Path,
    text: &str,
    line_idx: u32,
    line: &str,
    id_start: usize,
    snippet_support: bool,
) -> Option<CompletionItem> {
    let buffer_ids: Vec<SpecId> = spec_line_matches(text).map(|(_, m)| m.id).collect();
    let declared = frontmatter_prefix(text);
    let design = path.parent().and_then(|dir| repo.design_prefix_in(dir));
    // Each way of finding no ID is logged at debug level: the completion is
    // just empty, and the log is the only place to see why.
    let Some(prefix) = infer_file_prefix(
        declared.as_deref(),
        design.as_deref(),
        &buffer_ids,
        &repo.root,
        path,
    ) else {
        tracing::debug!(
            ?path,
            "no next spec ID: no usable `prefix:` frontmatter, design-doc prefix, ID in the file, or prefix from its path"
        );
        return None;
    };
    let in_use = repo
        .specs
        .iter()
        .flat_map(|f| f.specs.iter().map(|s| &s.id))
        .chain(&buffer_ids);
    let Some(next) = next_spec_id(&prefix, in_use) else {
        tracing::debug!(
            prefix,
            "no next spec ID: the prefix is not valid or the highest number in use overflows"
        );
        return None;
    };
    // The buffer's `next:` frontmatter, as lidc next-id and lid_next_spec_id
    // read it from disk: a deleted ID is not offered again.
    let Some(id) = lid_core::spec_ids::at_least_recorded_next(next.clone(), text) else {
        tracing::debug!(
            prefix,
            next = %next,
            "no next spec ID: it cannot be raised to the `next:` frontmatter value"
        );
        return None;
    };

    let (new_text, format) = if snippet_support {
        (
            format!("{id}**: The system shall $0"),
            InsertTextFormat::SNIPPET,
        )
    } else {
        (
            format!("{id}**: The system shall "),
            InsertTextFormat::PLAIN_TEXT,
        )
    };
    let range = byte_range_to_lsp_range(line_idx, line, &(id_start..line.len()));
    Some(CompletionItem {
        label: id.to_string(),
        kind: Some(CompletionItemKind::VALUE),
        detail: Some(format!("next free ID for {prefix}")),
        preselect: Some(true),
        insert_text_format: Some(format),
        text_edit: Some(CompletionTextEdit::Edit(TextEdit { range, new_text })),
        ..CompletionItem::default()
    })
}

fn is_arrow_doc(repo: &LidRepo, uri: &str) -> bool {
    let Ok(url) = Url::parse(uri) else {
        return false;
    };
    let Ok(path) = url.to_file_path() else {
        return false;
    };
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    path.starts_with(repo.root.join("docs").join("arrows"))
        && path.extension().is_some_and(|e| e == "md")
}

fn in_references_block(text: &str, line_idx: usize) -> bool {
    for line in text
        .lines()
        .take(line_idx)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        if let Some(heading) = line.strip_prefix("## ") {
            return heading.trim() == "References";
        }
    }
    false
}

fn section_heading_items() -> Vec<CompletionItem> {
    [
        ("HLD", "High-level design — links to the architecture doc"),
        (
            "LLD",
            "Low-level design — links to the implementation intent doc",
        ),
        (
            "EARS",
            "EARS spec file — links to the behavioural requirements",
        ),
        ("Tests", "Test and eval fixtures"),
        ("Code", "Source files and skill prompts"),
    ]
    .into_iter()
    .map(|(name, doc)| CompletionItem {
        label: name.to_owned(),
        kind: Some(CompletionItemKind::KEYWORD),
        detail: Some(format!("### {name}")),
        documentation: Some(Documentation::MarkupContent(MarkupContent {
            kind: MarkupKind::Markdown,
            value: doc.to_owned(),
        })),
        ..CompletionItem::default()
    })
    .collect()
}

fn make_completion_item(spec: &SpecLine) -> CompletionItem {
    let status = match spec.status {
        SpecStatus::Implemented => "[x] implemented",
        SpecStatus::Open => "[ ] open",
        SpecStatus::Deferred => "[D] deferred",
    };
    CompletionItem {
        label: spec.id.to_string(),
        kind: Some(CompletionItemKind::REFERENCE),
        detail: Some(status.to_owned()),
        documentation: Some(Documentation::MarkupContent(MarkupContent {
            kind: MarkupKind::Markdown,
            value: format!("**`{}`** — *{}*\n\n> {}", spec.id, status, spec.text),
        })),
        ..CompletionItem::default()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use lid_core::model::{SpecFile, SpecLine, SpecStatus};
    use lid_core::{ArrowIndex, SpecId, Unmapped};

    use super::*;

    fn repo_with_specs(ids: &[&str]) -> LidRepo {
        let root = PathBuf::from("/repo");
        let specs = vec![SpecFile {
            path: root.join("docs/specs/auth-specs.md"),
            specs: ids
                .iter()
                .enumerate()
                .map(|(i, id)| SpecLine {
                    id: SpecId::parse(id).unwrap(),
                    status: SpecStatus::Implemented,
                    text: format!("text for {id}"),
                    line: i + 1,
                })
                .collect(),
            implementing_artifacts: vec![],
            lld: None,
            prefix: None,
            malformed: vec![],
        }];
        LidRepo {
            root_hld: None,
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
            citations: vec![],
            decision_docs: vec![],
        }
    }

    /// Completion for a client that accepts snippets, as VS Code and LSP4IJ do.
    fn complete(
        repo: &LidRepo,
        uri: &str,
        text: &str,
        pos: Position,
    ) -> Option<CompletionResponse> {
        completions_at_position(repo, uri, text, pos, true)
    }

    fn position(line: u32, character: u32) -> Position {
        Position { line, character }
    }

    fn labels(resp: &CompletionResponse) -> Vec<String> {
        match resp {
            CompletionResponse::Array(items) => items.iter().map(|i| i.label.clone()).collect(),
            CompletionResponse::List(list) => list.items.iter().map(|i| i.label.clone()).collect(),
        }
    }

    #[test]
    fn after_at_spec_space_offers_all_specs() {
        let repo = repo_with_specs(&["AUTH-001", "BILL-002"]);
        let text = "// @spec ";
        let resp = complete(&repo, "file:///repo/src/auth.rs", text, position(0, 9)).unwrap();
        assert_eq!(labels(&resp), vec!["AUTH-001", "BILL-002"]);
    }

    #[test]
    fn prefix_filters_by_start() {
        let repo = repo_with_specs(&["AUTH-001", "AUTH-002", "BILL-001"]);
        let text = "// @spec AU";
        let resp = complete(&repo, "file:///repo/src/auth.rs", text, position(0, 11)).unwrap();
        let labels = labels(&resp);
        assert_eq!(labels, vec!["AUTH-001", "AUTH-002"]);
    }

    #[test]
    fn full_prefix_returns_single_exact_match() {
        let repo = repo_with_specs(&["AUTH-001", "AUTH-002"]);
        let text = "// @spec AUTH-001";
        let resp = complete(&repo, "file:///repo/src/auth.rs", text, position(0, 17)).unwrap();
        assert_eq!(labels(&resp), vec!["AUTH-001"]);
    }

    #[test]
    fn after_comma_offers_all_specs_again() {
        let repo = repo_with_specs(&["AUTH-001", "BILL-002"]);
        let text = "// @spec AUTH-001, ";
        let resp = complete(&repo, "file:///repo/src/auth.rs", text, position(0, 19)).unwrap();
        assert_eq!(labels(&resp), vec!["AUTH-001", "BILL-002"]);
    }

    #[test]
    fn after_comma_with_prefix_filters() {
        let repo = repo_with_specs(&["AUTH-001", "AUTH-002", "BILL-003"]);
        let text = "// @spec AUTH-001, B";
        let resp = complete(&repo, "file:///repo/src/auth.rs", text, position(0, 20)).unwrap();
        assert_eq!(labels(&resp), vec!["BILL-003"]);
    }

    #[test]
    fn outside_at_spec_context_returns_none() {
        let repo = repo_with_specs(&["AUTH-001"]);
        let text = "fn login() {}";
        assert!(complete(&repo, "file:///repo/src/auth.rs", text, position(0, 5)).is_none());
    }

    #[test]
    fn pseudo_keyword_does_not_trigger() {
        let repo = repo_with_specs(&["AUTH-001"]);
        // `@specification` looks like `@spec` followed by `ification`,
        // which is a word continuation — must not trigger completion.
        let text = "// @specification of AUTH-";
        assert!(complete(&repo, "file:///repo/src/auth.rs", text, position(0, 26)).is_none());
    }

    #[test]
    fn lowercase_after_at_spec_does_not_trigger() {
        let repo = repo_with_specs(&["AUTH-001"]);
        // After @spec, the typed prefix must be valid spec-ID chars
        // (uppercase / digit / hyphen). Lowercase means we're not in
        // a citation list anymore.
        let text = "// @spec foo";
        assert!(complete(&repo, "file:///repo/src/auth.rs", text, position(0, 12)).is_none());
    }

    #[test]
    fn completion_item_carries_status_and_docs() {
        let repo = repo_with_specs(&["AUTH-001"]);
        let text = "// @spec ";
        let resp = complete(&repo, "file:///repo/src/auth.rs", text, position(0, 9)).unwrap();
        let items = match &resp {
            CompletionResponse::Array(items) => items,
            CompletionResponse::List(list) => &list.items,
        };
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.label, "AUTH-001");
        assert_eq!(item.kind, Some(CompletionItemKind::REFERENCE));
        assert!(item.detail.as_deref().unwrap().contains("implemented"));
        match &item.documentation {
            Some(Documentation::MarkupContent(m)) => {
                assert!(m.value.contains("AUTH-001"));
                assert!(m.value.contains("text for AUTH-001"));
            }
            other => panic!("expected markup documentation, got {other:?}"),
        }
    }

    #[test]
    fn empty_repo_returns_empty_array() {
        let repo = repo_with_specs(&[]);
        let text = "// @spec ";
        let resp = complete(&repo, "file:///repo/src/auth.rs", text, position(0, 9)).unwrap();
        assert_eq!(labels(&resp), Vec::<String>::new());
    }

    // ── Section heading completions ────────────────────────────────────

    const ARROW_URI: &str = "file:///repo/docs/arrows/auth.md";
    const NON_ARROW_URI: &str = "file:///repo/docs/intent/auth/auth-design.md";

    const ARROW_TEXT: &str = "\
# Arrow: auth

## Status

ok

## References

### ";

    #[test]
    fn section_completions_trigger_on_triple_hash_in_references() {
        let repo = repo_with_specs(&[]);
        // Cursor after "### " on line 8 (0-indexed)
        let resp = complete(&repo, ARROW_URI, ARROW_TEXT, position(8, 4)).unwrap();
        assert_eq!(labels(&resp).len(), 5);
    }

    #[test]
    fn section_completions_skip_headings_with_markup() {
        // `*` is a trigger character; `### **` is not a section name being typed.
        let repo = repo_with_specs(&[]);
        let text = format!("{ARROW_TEXT}**");
        assert!(complete(&repo, ARROW_URI, &text, position(8, 6)).is_none());
        let text = format!("{ARROW_TEXT}HL");
        assert_eq!(
            labels(&complete(&repo, ARROW_URI, &text, position(8, 6)).unwrap()).len(),
            5
        );
    }

    #[test]
    fn section_completions_return_five_items_with_docs() {
        let repo = repo_with_specs(&[]);
        let resp = complete(&repo, ARROW_URI, ARROW_TEXT, position(8, 4)).unwrap();
        let items = match &resp {
            CompletionResponse::Array(items) => items,
            CompletionResponse::List(l) => &l.items,
        };
        assert_eq!(items.len(), 5);
        let expected = ["HLD", "LLD", "EARS", "Tests", "Code"];
        for (item, name) in items.iter().zip(expected) {
            assert_eq!(item.label, name);
            assert_eq!(item.kind, Some(CompletionItemKind::KEYWORD));
            assert_eq!(item.detail.as_deref(), Some(format!("### {name}").as_str()));
            assert!(item.documentation.is_some());
        }
    }

    #[test]
    fn section_completions_do_not_trigger_in_non_arrow_doc() {
        let repo = repo_with_specs(&[]);
        // Same content but URI is not under docs/arrows/ → falls through to @spec (None)
        assert!(complete(&repo, NON_ARROW_URI, ARROW_TEXT, position(8, 4)).is_none());
    }

    #[test]
    fn section_completions_do_not_trigger_outside_references_block() {
        let repo = repo_with_specs(&[]);
        let text = "\
## Architecture

### ";
        // Nearest H2 is "Architecture", not "References"
        assert!(complete(&repo, ARROW_URI, text, position(2, 4)).is_none());
    }

    #[test]
    fn section_completions_do_not_trigger_after_later_h2_overrides_references() {
        let repo = repo_with_specs(&[]);
        let text = "\
## References

### HLD

- docs/hld.md

## Architecture

### ";
        // Nearest H2 before line 8 is "Architecture" — not inside References anymore
        assert!(complete(&repo, ARROW_URI, text, position(8, 4)).is_none());
    }

    #[test]
    fn section_completions_do_not_trigger_on_double_hash() {
        let repo = repo_with_specs(&[]);
        let text = "\
## References

## ";
        // "## " is an H2 line, not H3 — no section completions
        assert!(complete(&repo, ARROW_URI, text, position(2, 3)).is_none());
    }

    #[test]
    fn in_references_block_false_with_no_preceding_h2() {
        assert!(!in_references_block("### ", 0));
        assert!(!in_references_block("some prose\n### ", 1));
    }

    #[test]
    fn cursor_inside_a_multibyte_char_does_not_panic() {
        let repo = repo_with_specs(&["AUTH-001"]);
        // `😀` is two UTF-16 units; column 1 falls between them.
        let resp = complete(&repo, "src/a.rs", "😀@spec ", position(0, 1));
        assert!(
            resp.is_none(),
            "cursor before `@spec` offers nothing: {resp:?}"
        );
        // A column on a char boundary after the emoji still works.
        let resp = complete(&repo, "src/a.rs", "😀@spec ", position(0, 8)).unwrap();
        assert_eq!(labels(&resp), vec!["AUTH-001".to_owned()]);
    }

    #[test]
    fn prefix_after_non_ascii_text_filters_by_utf16_column() {
        let repo = repo_with_specs(&["AUTH-001", "BILL-001"]);
        let resp = complete(&repo, "src/a.rs", "// é — @spec AU", position(0, 15)).unwrap();
        assert_eq!(labels(&resp), vec!["AUTH-001".to_owned()]);
    }

    // ── New spec line: next free ID ──────────────────────────────────────

    const SPECS: &str = "file:///repo/docs/intent/auth/auth-specs.md";

    /// `repo_with_specs` plus another spec file elsewhere in the project.
    fn with_other_file(mut repo: LidRepo, ids: &[&str]) -> LidRepo {
        let other = repo_with_specs(ids).specs.remove(0);
        repo.specs.push(SpecFile {
            path: repo.root.join("docs/intent/other/other-specs.md"),
            ..other
        });
        repo
    }

    /// The single next-ID item for `text` with the cursor at the end of its last line.
    fn next_id(repo: &LidRepo, uri: &str, text: &str, snippets: bool) -> Option<CompletionItem> {
        let last = text.lines().count().saturating_sub(1);
        let line = text.lines().last().unwrap_or("");
        let pos = position(
            u32::try_from(last).unwrap(),
            u32::try_from(line.encode_utf16().count()).unwrap(),
        );
        match completions_at_position(repo, uri, text, pos, snippets)? {
            CompletionResponse::Array(mut items) => {
                assert_eq!(items.len(), 1, "one next-ID item: {items:?}");
                items.pop()
            }
            CompletionResponse::List(_) => panic!("array expected"),
        }
    }

    fn edit(item: &CompletionItem) -> &TextEdit {
        match item.text_edit.as_ref().unwrap() {
            CompletionTextEdit::Edit(e) => e,
            CompletionTextEdit::InsertAndReplace(_) => panic!("plain edit expected"),
        }
    }

    const AUTH_FILE: &str = "---\nprefix: AUTH\n---\n# auth\n\n- [x] **AUTH-001**: a\n- [ ] **AUTH-002**: b\n- [ ] **AUTH-004**: c\n";

    #[test]
    fn new_spec_line_offers_the_next_free_id_as_a_snippet() {
        let repo = repo_with_specs(&["AUTH-001", "AUTH-002", "AUTH-004"]);
        let text = format!("{AUTH_FILE}- [ ] **");
        let item = next_id(&repo, SPECS, &text, true).unwrap();
        assert_eq!(item.label, "AUTH-005");
        assert_eq!(item.insert_text_format, Some(InsertTextFormat::SNIPPET));
        assert_eq!(item.kind, Some(CompletionItemKind::VALUE));
        assert_eq!(item.detail.as_deref(), Some("next free ID for AUTH"));
        assert_eq!(item.preselect, Some(true));
        let e = edit(&item);
        assert_eq!(e.new_text, "AUTH-005**: The system shall $0");
        assert_eq!((e.range.start.line, e.range.start.character), (8, 8));
        assert_eq!((e.range.end.line, e.range.end.character), (8, 8));
    }

    // @spec CORE-016
    #[test]
    fn next_id_honours_the_buffer_high_water_mark() {
        let repo = repo_with_specs(&["AUTH-001", "AUTH-002", "AUTH-004"]);
        let text = format!(
            "{}- [ ] **",
            AUTH_FILE.replacen("prefix: AUTH\n", "prefix: AUTH\nnext: 9\n", 1)
        );
        let item = next_id(&repo, SPECS, &text, true).unwrap();
        assert_eq!(item.label, "AUTH-009");
    }

    #[test]
    fn plain_text_when_the_client_has_no_snippets() {
        let repo = repo_with_specs(&["AUTH-001"]);
        let text = format!("{AUTH_FILE}- [ ] **");
        let item = next_id(&repo, SPECS, &text, false).unwrap();
        assert_eq!(item.insert_text_format, Some(InsertTextFormat::PLAIN_TEXT));
        assert_eq!(edit(&item).new_text, "AUTH-005**: The system shall ");
    }

    #[test]
    fn done_and_deferred_markers_trigger_too() {
        let repo = repo_with_specs(&[]);
        for marker in ["x", "D"] {
            let text = format!("{AUTH_FILE}- [{marker}] **");
            assert_eq!(
                next_id(&repo, SPECS, &text, true).unwrap().label,
                "AUTH-005"
            );
        }
    }

    #[test]
    fn backticked_markers_trigger_too() {
        let repo = repo_with_specs(&[]);
        for marker in ["`[ ]`", "`[x]`", "`[D]`"] {
            let text = format!("{AUTH_FILE}- {marker} **");
            let item = next_id(&repo, SPECS, &text, true).unwrap();
            assert_eq!(item.label, "AUTH-005", "{marker}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn next_id_is_offered_through_a_symlinked_root() {
        let dir = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(dir.path()).unwrap().join("real");
        std::fs::create_dir_all(real.join("docs/intent/auth")).unwrap();
        std::fs::write(real.join("docs/intent/auth/auth-specs.md"), AUTH_FILE).unwrap();
        let alias = real.with_file_name("alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let mut repo = repo_with_specs(&[]);
        repo.root = real;
        let uri = Url::from_file_path(alias.join("docs/intent/auth/auth-specs.md")).unwrap();
        let text = format!("{AUTH_FILE}- [ ] **");
        let item = next_id(&repo, uri.as_str(), &text, true).unwrap();
        assert_eq!(item.label, "AUTH-005");
    }

    #[cfg(unix)]
    #[test]
    fn section_completions_through_a_symlinked_root() {
        let dir = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(dir.path()).unwrap().join("real");
        std::fs::create_dir_all(real.join("docs/arrows")).unwrap();
        std::fs::write(real.join("docs/arrows/auth.md"), ARROW_TEXT).unwrap();
        let alias = real.with_file_name("alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let mut repo = repo_with_specs(&[]);
        repo.root = real;
        let uri = Url::from_file_path(alias.join("docs/arrows/auth.md")).unwrap();
        let resp = complete(&repo, uri.as_str(), ARROW_TEXT, position(8, 4)).unwrap();
        assert_eq!(labels(&resp).len(), 5);
    }

    #[test]
    fn without_frontmatter_the_prefix_is_inferred_from_the_ids() {
        let repo = repo_with_specs(&[]);
        let text = "# auth\n\n- [x] **BILL-001**: a\n- [x] **BILL-002**: b\n- [ ] **";
        assert_eq!(next_id(&repo, SPECS, text, true).unwrap().label, "BILL-003");
    }

    #[test]
    fn empty_file_without_frontmatter_uses_the_path() {
        let repo = repo_with_specs(&[]);
        assert_eq!(
            next_id(&repo, SPECS, "- [ ] **", true).unwrap().label,
            "AUTH-001"
        );
    }

    #[test]
    fn design_doc_prefix_seeds_the_next_id() {
        let mut repo = repo_with_specs(&[]);
        repo.llds.push(lid_core::model::LldDoc {
            path: repo
                .root
                .join("docs/intent/task-tracker/task-tracker-design.md"),
            prefix: Some("TASK".into()),
            decisions_table: false,
            decisions: vec![],
            spec_lines: vec![],
        });
        let uri = "file:///repo/docs/intent/task-tracker/task-tracker-specs.md";
        assert_eq!(
            next_id(&repo, uri, "- [ ] **", true).unwrap().label,
            "TASK-001"
        );
    }

    #[test]
    fn nested_scheme_continues_its_own_sequence() {
        let repo = repo_with_specs(&["AUTH-007"]);
        let text = "---\nprefix: AUTH-UI\n---\n- [x] **AUTH-UI-003**: a\n- [ ] **";
        let uri = "file:///repo/docs/intent/auth/ui/ui-specs.md";
        assert_eq!(
            next_id(&repo, uri, text, true).unwrap().label,
            "AUTH-UI-004"
        );
    }

    #[test]
    fn ids_in_other_files_are_never_offered_again() {
        let repo = with_other_file(repo_with_specs(&["AUTH-001"]), &["AUTH-009"]);
        let text = format!("{AUTH_FILE}- [ ] **");
        assert_eq!(
            next_id(&repo, SPECS, &text, true).unwrap().label,
            "AUTH-010"
        );
    }

    #[test]
    fn unsaved_lines_in_the_buffer_count() {
        // The snapshot lags until save; the buffer already has AUTH-005.
        let repo = repo_with_specs(&["AUTH-001"]);
        let text = format!("{AUTH_FILE}- [ ] **AUTH-005**: d\n- [ ] **");
        assert_eq!(
            next_id(&repo, SPECS, &text, true).unwrap().label,
            "AUTH-006"
        );
    }

    #[test]
    fn typed_id_characters_are_replaced() {
        let repo = repo_with_specs(&[]);
        let text = format!("{AUTH_FILE}- [ ] **AU");
        let item = next_id(&repo, SPECS, &text, true).unwrap();
        let r = edit(&item).range;
        assert_eq!((r.start.character, r.end.character), (8, 10));
    }

    #[test]
    fn trailing_markup_after_the_cursor_is_replaced() {
        let repo = repo_with_specs(&[]);
        let text = format!("{AUTH_FILE}- [ ] ****:");
        let pos = position(8, 8);
        let Some(CompletionResponse::Array(items)) =
            completions_at_position(&repo, SPECS, &text, pos, true)
        else {
            panic!("items expected");
        };
        let r = edit(&items[0]).range;
        assert_eq!((r.start.character, r.end.character), (8, 11));
    }

    #[test]
    fn no_next_id_outside_a_new_spec_line() {
        let repo = repo_with_specs(&["AUTH-001"]);
        // Real text after the cursor: an existing spec line is being edited.
        let text = format!("{AUTH_FILE}- [ ] **AUTH-003**: text");
        assert!(completions_at_position(&repo, SPECS, &text, position(8, 8), true).is_none());
        // Not shaped like a spec line.
        for line in ["* **", "- **", "- [?] **"] {
            let text = format!("{AUTH_FILE}{line}");
            assert!(next_id(&repo, SPECS, &text, true).is_none(), "{line}");
        }
        // Not a specs file.
        let text = format!("{AUTH_FILE}- [ ] **");
        for uri in [
            "file:///repo/docs/intent/auth/auth-design.md",
            "file:///repo/docs/arrows/auth.md",
            "file:///repo/src/auth.rs",
            "file:///elsewhere/auth-specs.md",
        ] {
            assert!(next_id(&repo, uri, &text, true).is_none(), "{uri}");
        }
    }

    #[test]
    fn crlf_buffer_and_auto_closed_markup() {
        let repo = repo_with_specs(&[]);
        let text = "---\r\nprefix: AUTH\r\n---\r\n- [x] **AUTH-001**: a\r\n- [ ] ****\r\n";
        let Some(CompletionResponse::Array(items)) =
            completions_at_position(&repo, SPECS, text, position(4, 8), true)
        else {
            panic!("items expected");
        };
        assert_eq!(items[0].label, "AUTH-002");
        let r = edit(&items[0]).range;
        assert_eq!((r.start.character, r.end.character), (8, 10));
    }
}
