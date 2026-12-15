//! `textDocument/publishDiagnostics` for the active buffer.
//!
//! Two diagnostic producers:
//!
//! * `diagnostics_for_buffer` — source / test files. Flags reverse
//!   orphans: citations (`@spec SPEC-ID`, or a `spec_ids` entry in a JSON
//!   file) whose ID isn't defined in any spec file. It also adds a hint,
//!   code `dropped-citation`, on text that looks like a citation but is not
//!   read as one (`find_dropped_citations`): an `@spec` hidden by a stray
//!   backtick, a `spec_ids` entry that is not a valid ID or not a string.
//!
//! * `diagnostics_for_spec_buffer` — `*-specs.md` files. Flags coverage
//!   gaps (`[x]` spec with no citation in a test) and status
//!   mismatches (`[ ]`/`[D]` spec that already has citations).
//!
//! Each mirrors a `lid-core` check (`reverse-orphan`, `coverage`,
//! `spec-status-counts`): it builds that check's finding, so code, severity
//! and message (with its `Fix:`) are the same, but reads the unsaved
//! buffer. Like `lidc check` it reports only the checks the project's
//! settings run, and none its baseline records. For an open file they
//! stand in for those checks' workspace findings (see
//! `workspace_diagnostics`).

use std::collections::BTreeSet;
use std::path::Path;

use super::position::byte_range_to_lsp_range;
use super::workspace_diagnostics::finding_to_diagnostic;
use lid_core::checks::{Finding, coverage, reverse_orphan, spec_status_counts};
use lid_core::model::{CitationKind, SpecStatus};
use lid_core::parse::markdown::spec_line_matches;
use lid_core::parse::source::{
    PathClassifier, find_citations_in_text, find_dropped_citations, would_scan,
};
use lid_core::{LidRepo, SpecId};
use tower_lsp::lsp_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Range};

/// Diagnostic code of the hint on citation-looking text that is not read
/// as a citation. Not a check: `lidc check` has no counterpart.
pub const DROPPED_CITATION_CODE: &str = "dropped-citation";

/// `findings` as diagnostics over their ranges, less those of checks the
/// project's settings do not run and those its baseline records.
fn to_diagnostics(repo: &LidRepo, findings: Vec<(Finding, Range)>) -> Vec<Diagnostic> {
    let settings = repo.settings();
    let mut findings: Vec<(Finding, Range)> = findings
        .into_iter()
        .filter(|(f, _)| settings.runs(f.check))
        .collect();
    if let Some(path) = settings.baseline {
        let all: Vec<Finding> = findings.iter().map(|(f, _)| f.clone()).collect();
        match lid_core::settings::split_by_baseline(repo, all, &path) {
            // `new` keeps the order of `findings`, so it pairs back up with
            // the ranges in one pass.
            Ok(split) => {
                let mut new = split.new.into_iter().peekable();
                findings.retain(|(f, _)| new.next_if_eq(f).is_some());
            }
            // As on load: a baseline that cannot be read hides nothing.
            Err(e) => tracing::debug!(error = %e, "settings.baseline not applied"),
        }
    }
    findings
        .into_iter()
        .map(|(f, range)| Diagnostic {
            range,
            ..finding_to_diagnostic(&f)
        })
        .collect()
}

/// Compute diagnostics for the buffer `text` of the file at `path` against
/// the repository's known spec IDs, plus a hint on each piece of
/// citation-looking text that is not read as a citation.
///
/// Empty result when the buffer has no citations, every cited ID is
/// defined, the file is not code or a test (a `@spec` mention in
/// documentation is an example, as `lid-core` treats it), or the
/// workspace scan leaves the file out (a nested LID project, a hidden or
/// ignored path), or, for the hints, nothing citation-like is dropped.
#[must_use]
pub fn diagnostics_for_buffer(repo: &LidRepo, path: &Path, text: &str) -> Vec<Diagnostic> {
    if !would_scan(&repo.root, &repo.root.join(path)) {
        return Vec::new();
    }
    let rel = path.strip_prefix(&repo.root).unwrap_or(path);
    if !PathClassifier::from_arrow_docs(&repo.arrow_docs)
        .classify(rel)
        .is_source_reference()
    {
        return Vec::new();
    }
    let known: BTreeSet<&SpecId> = repo
        .specs
        .iter()
        .flat_map(|f| f.specs.iter().map(|s| &s.id))
        .collect();

    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for c in find_citations_in_text(path, text) {
        if known.contains(&c.id) {
            continue;
        }
        let Some(line) = lines.get(c.line) else {
            continue;
        };
        let line_num = u32::try_from(c.line).unwrap_or(u32::MAX);
        out.push((
            reverse_orphan::finding(&c.id, path.to_path_buf(), c.line + 1),
            byte_range_to_lsp_range(line_num, line, &c.byte_range),
        ));
    }
    let mut diagnostics = to_diagnostics(repo, out);
    for d in find_dropped_citations(path, text) {
        let Some(line) = lines.get(d.line) else {
            continue;
        };
        let line_num = u32::try_from(d.line).unwrap_or(u32::MAX);
        diagnostics.push(Diagnostic {
            range: byte_range_to_lsp_range(line_num, line, &d.byte_range),
            severity: Some(DiagnosticSeverity::HINT),
            code: Some(NumberOrString::String(DROPPED_CITATION_CODE.into())),
            source: Some(env!("CARGO_PKG_NAME").to_owned()),
            message: d.reason.message().to_owned(),
            ..Diagnostic::default()
        });
    }
    diagnostics
}

/// Compute diagnostics for the buffer `text` of the spec file (`*-specs.md`)
/// at `path`.
///
/// Scans for spec lines (`- [x] **ID**: …`) and flags two mismatches, as
/// `lid-core`'s checks do:
/// * `[x]` (implemented) with no citation in a test
///   → `Warning` / code `coverage`.
/// * `[ ]` or `[D]` cited from code or tests (a `@spec` mention in
///   documentation is an example, not a reference)
///   → `Warning` / code `spec-status-counts`.
///
/// The diagnostic range covers the bare spec ID (the text inside `**…**`)
/// so the squiggly appears precisely under the identifier, matching the
/// position that hover and go-to-references already highlight.
#[must_use]
pub fn diagnostics_for_spec_buffer(repo: &LidRepo, path: &Path, text: &str) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let lines: Vec<&str> = text.lines().collect();

    for (line_idx, m) in spec_line_matches(text) {
        let line_num = u32::try_from(line_idx).unwrap_or(u32::MAX);
        let Some(line) = lines.get(line_idx) else {
            continue;
        };

        let cited = repo
            .citations
            .iter()
            .any(|c| c.id == m.id && c.kind.is_source_reference());
        let tested = repo
            .citations
            .iter()
            .any(|c| c.id == m.id && c.kind == CitationKind::Test);
        let finding = match m.status {
            SpecStatus::Implemented if !tested => {
                Some(coverage::finding(&m.id, path.to_path_buf(), line_idx + 1))
            }
            SpecStatus::Open | SpecStatus::Deferred if cited => {
                spec_status_counts::finding(&m.id, m.status, path.to_path_buf(), line_idx + 1)
            }
            _ => None,
        };
        if let Some(f) = finding {
            out.push((f, byte_range_to_lsp_range(line_num, line, &m.id_byte_range)));
        }
    }

    to_diagnostics(repo, out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use lid_core::model::{CitationKind, SpecCitation, SpecFile, SpecLine, SpecStatus};
    use lid_core::{ArrowIndex, Unmapped};
    use tower_lsp::lsp_types::{DiagnosticSeverity, NumberOrString};

    use super::*;

    fn repo_with_spec(id: &str) -> LidRepo {
        let root = PathBuf::from("/repo");
        LidRepo {
            root_hld: None,
            skipped: Vec::new(),
            root: root.clone(),
            index: ArrowIndex {
                problems: Vec::new(),
                settings: lid_core::model::Settings::default(),
                schema_version: 1,
                last_updated: None,
                taxonomy: BTreeMap::new(),
                arrows: BTreeMap::new(),
                unmapped: Unmapped::default(),
            },
            specs: vec![SpecFile {
                path: root.join("docs/specs/auth-specs.md"),
                specs: vec![SpecLine {
                    id: SpecId::parse(id).unwrap(),
                    status: SpecStatus::Implemented,
                    text: "text".into(),
                    line: 1,
                }],
                implementing_artifacts: vec![],
                lld: None,
                prefix: None,
                malformed: vec![],
            }],
            llds: vec![],
            arrow_docs: vec![],
            citations: vec![],
            decision_docs: vec![],
        }
    }

    #[test]
    fn a_spec_mention_inside_a_string_literal_is_not_checked() {
        let repo = repo_with_spec("AUTH-001");
        let path = std::path::Path::new("/repo/tests/x.py");
        let diags = diagnostics_for_buffer(&repo, path, "s = \"# @spec NOPE-001\"\n");
        assert!(diags.is_empty(), "got {diags:?}");
        let diags = diagnostics_for_buffer(&repo, path, "# @spec NOPE-001\n");
        assert_eq!(diags.len(), 1, "got {diags:?}");
        assert!(diags[0].message.contains("NOPE-001"));
    }

    #[test]
    fn dropped_citation_looking_text_yields_a_hint() {
        let repo = repo_with_spec("AUTH-001");
        let diags = diagnostics_for_buffer(
            &repo,
            Path::new("src/x.rs"),
            "// don't use ` here; @spec AUTH-001 (see `x`)\n/// write `@spec AUTH-001`\n",
        );
        assert_eq!(diags.len(), 1, "got {diags:?}");
        assert_eq!(diags[0].severity, Some(DiagnosticSeverity::HINT));
        assert_eq!(
            diags[0].code,
            Some(NumberOrString::String("dropped-citation".into()))
        );
        assert_eq!(
            (diags[0].range.start.character, diags[0].range.end.character),
            (21, 35)
        );
        let diags = diagnostics_for_buffer(
            &repo,
            Path::new("evals/evals.json"),
            "{\"spec_ids\": [\"AUTH-001\", \"auth-002\"]}\n",
        );
        assert_eq!(diags.len(), 1, "got {diags:?}");
        assert!(diags[0].message.contains("not a valid spec ID"));
    }

    #[test]
    fn known_spec_citation_yields_no_diagnostic() {
        let repo = repo_with_spec("AUTH-001");
        let diags = diagnostics_for_buffer(&repo, Path::new("src/x.rs"), "// @spec AUTH-001\n");
        assert!(diags.is_empty(), "got {diags:?}");
    }

    #[test]
    fn unknown_spec_citation_yields_an_error_diagnostic() {
        let repo = repo_with_spec("AUTH-001");
        let diags = diagnostics_for_buffer(
            &repo,
            Path::new("src/x.rs"),
            "// @spec UNKNOWN-001\nfn x() {}\n",
        );
        assert_eq!(diags.len(), 1);
        let d = &diags[0];
        assert_eq!(d.severity, Some(DiagnosticSeverity::ERROR));
        assert!(d.message.contains("UNKNOWN-001"));
        assert_eq!(
            d.code,
            Some(NumberOrString::String("reverse-orphan".into()))
        );
        assert_eq!(d.source.as_deref(), Some(env!("CARGO_PKG_NAME")));
    }

    #[test]
    fn diagnostic_range_covers_the_offending_spec_id() {
        let repo = repo_with_spec("AUTH-001");
        let diags = diagnostics_for_buffer(&repo, Path::new("src/x.rs"), "// @spec UNKNOWN-001\n");
        let r = diags[0].range;
        // "UNKNOWN-001" sits at bytes 9..20 in `// @spec UNKNOWN-001`.
        assert_eq!(r.start.line, 0);
        assert_eq!(r.start.character, 9);
        assert_eq!(r.end.character, 20);
    }

    #[test]
    fn prose_after_citation_yields_no_diagnostic() {
        let repo = repo_with_spec("AUTH-001");
        let diags = diagnostics_for_buffer(
            &repo,
            Path::new("src/x.rs"),
            "// @spec AUTH-001 — hashes with SHA-256\n",
        );
        assert!(diags.is_empty(), "got {diags:?}");
    }

    #[test]
    fn buffer_without_at_spec_yields_no_diagnostics() {
        let repo = repo_with_spec("AUTH-001");
        let diags = diagnostics_for_buffer(
            &repo,
            Path::new("src/x.rs"),
            "const SPECS = ['AUTH-001'];\n",
        );
        assert!(diags.is_empty(), "{diags:?}");
    }

    #[test]
    fn one_diagnostic_per_offending_citation() {
        let repo = repo_with_spec("AUTH-001");
        let text = "// @spec UNKNOWN-001\nfn a() {}\n// @spec ALSO-MISSING-002\n";
        let diags = diagnostics_for_buffer(&repo, Path::new("src/x.rs"), text);
        assert_eq!(diags.len(), 2);
        assert_eq!(diags[0].range.start.line, 0);
        assert_eq!(diags[1].range.start.line, 2);
    }

    #[test]
    fn mixed_known_and_unknown_only_flags_unknown() {
        let repo = repo_with_spec("AUTH-001");
        let text = "// @spec AUTH-001, UNKNOWN-002\n";
        let diags = diagnostics_for_buffer(&repo, Path::new("src/x.rs"), text);
        assert_eq!(diags.len(), 1);
        assert!(diags[0].message.contains("UNKNOWN-002"));
    }

    #[test]
    fn an_unknown_citation_in_an_eval_yaml_buffer_is_flagged() {
        let repo = repo_with_spec("AUTH-001");
        let diags =
            diagnostics_for_buffer(&repo, Path::new("evals/c/case.yaml"), "# @spec NOPE-001\n");
        assert_eq!(diags.len(), 1, "got {diags:?}");
        assert!(diags[0].message.contains("NOPE-001"));
    }

    #[test]
    fn a_prose_mention_in_a_doc_buffer_is_not_a_reverse_orphan() {
        let repo = repo_with_spec("AUTH-001");
        let path = Path::new("/repo/docs/intent/auth/auth-lld.md");
        let diags = diagnostics_for_buffer(&repo, path, "e.g. `@spec FOO-999` in prose\n");
        assert!(diags.is_empty(), "got {diags:?}");
    }

    // ── diagnostics_for_spec_buffer ──────────────────────────────────────────

    fn spec_path() -> &'static Path {
        Path::new("/repo/docs/intent/auth/auth-specs.md")
    }

    fn repo_with_spec_and_citations(
        id: &str,
        status: SpecStatus,
        citation_files: &[&str],
    ) -> LidRepo {
        let root = PathBuf::from("/repo");
        let citations = citation_files
            .iter()
            .map(|p| SpecCitation {
                id: SpecId::parse(id).unwrap(),
                file: root.join(p),
                line: 1,
                kind: CitationKind::Test,
            })
            .collect();
        LidRepo {
            root_hld: None,
            skipped: Vec::new(),
            root: root.clone(),
            index: ArrowIndex {
                problems: Vec::new(),
                settings: lid_core::model::Settings::default(),
                schema_version: 1,
                last_updated: None,
                taxonomy: BTreeMap::new(),
                arrows: BTreeMap::new(),
                unmapped: Unmapped::default(),
            },
            specs: vec![SpecFile {
                path: root.join("docs/intent/auth/auth-specs.md"),
                specs: vec![SpecLine {
                    id: SpecId::parse(id).unwrap(),
                    status,
                    text: "text".into(),
                    line: 1,
                }],
                implementing_artifacts: vec![],
                lld: None,
                prefix: None,
                malformed: vec![],
            }],
            llds: vec![],
            arrow_docs: vec![],
            citations,
            decision_docs: vec![],
        }
    }

    #[test]
    fn implemented_spec_with_citation_yields_no_diagnostic() {
        let repo = repo_with_spec_and_citations(
            "AUTH-001",
            SpecStatus::Implemented,
            &["tests/auth_test.rs"],
        );
        let text = "- [x] **AUTH-001**: When the user logs in\n";
        let found = diagnostics_for_spec_buffer(&repo, spec_path(), text);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn implemented_spec_without_citation_yields_warning() {
        let repo = repo_with_spec_and_citations("AUTH-001", SpecStatus::Implemented, &[]);
        let text = "- [x] **AUTH-001**: When the user logs in\n";
        let diags = diagnostics_for_spec_buffer(&repo, spec_path(), text);
        assert_eq!(diags.len(), 1);
        let d = &diags[0];
        assert_eq!(d.severity, Some(DiagnosticSeverity::WARNING));
        assert_eq!(d.code, Some(NumberOrString::String("coverage".into())));
        assert!(d.message.contains("AUTH-001"));
        assert!(d.message.contains("[x]"));
    }

    #[test]
    fn coverage_diagnostic_range_covers_bare_id() {
        let repo = repo_with_spec_and_citations("AUTH-001", SpecStatus::Implemented, &[]);
        let text = "- [x] **AUTH-001**: text\n";
        let diags = diagnostics_for_spec_buffer(&repo, spec_path(), text);
        let r = diags[0].range;
        // "AUTH-001" starts at byte 8 in `- [x] **AUTH-001**: …` (after `**`)
        assert_eq!(r.start.line, 0);
        assert_eq!(r.start.character, 8);
        assert_eq!(r.end.character, 16);
    }

    #[test]
    fn open_spec_with_citation_yields_warning() {
        let repo =
            repo_with_spec_and_citations("AUTH-001", SpecStatus::Open, &["tests/auth_test.rs"]);
        let text = "- [ ] **AUTH-001**: When the user logs in\n";
        let diags = diagnostics_for_spec_buffer(&repo, spec_path(), text);
        assert_eq!(diags.len(), 1);
        let d = &diags[0];
        assert_eq!(d.severity, Some(DiagnosticSeverity::WARNING));
        assert_eq!(
            d.code,
            Some(NumberOrString::String("spec-status-counts".into()))
        );
        assert!(d.message.contains("AUTH-001"));
        assert!(d.message.contains("[ ]"));
    }

    #[test]
    fn deferred_spec_with_citation_yields_warning() {
        let repo =
            repo_with_spec_and_citations("AUTH-001", SpecStatus::Deferred, &["tests/auth_test.rs"]);
        let text = "- [D] **AUTH-001**: When the user logs in\n";
        let diags = diagnostics_for_spec_buffer(&repo, spec_path(), text);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].severity, Some(DiagnosticSeverity::WARNING));
        assert!(diags[0].message.contains("[D]"));
    }

    #[test]
    fn documentation_mentions_do_not_count_as_citations() {
        let mut open =
            repo_with_spec_and_citations("AUTH-001", SpecStatus::Open, &["docs/notes.md"]);
        open.citations[0].kind = CitationKind::Other;
        let found = diagnostics_for_spec_buffer(&open, spec_path(), "- [ ] **AUTH-001**: x\n");
        assert_eq!(found.len(), 0, "{found:?}");

        let mut implemented =
            repo_with_spec_and_citations("AUTH-001", SpecStatus::Implemented, &["docs/notes.md"]);
        implemented.citations[0].kind = CitationKind::Other;
        let found =
            diagnostics_for_spec_buffer(&implemented, spec_path(), "- [x] **AUTH-001**: x\n");
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].code,
            Some(NumberOrString::String("coverage".into()))
        );
    }

    #[test]
    fn spec_file_mentions_do_not_count_as_citations() {
        let spec_file = &["docs/intent/x/x-specs.md"];
        let mut open = repo_with_spec_and_citations("AUTH-001", SpecStatus::Open, spec_file);
        open.citations[0].kind = CitationKind::Spec;
        let found = diagnostics_for_spec_buffer(&open, spec_path(), "- [ ] **AUTH-001**: x\n");
        assert_eq!(found.len(), 0, "{found:?}");

        let mut implemented =
            repo_with_spec_and_citations("AUTH-001", SpecStatus::Implemented, spec_file);
        implemented.citations[0].kind = CitationKind::Spec;
        let found =
            diagnostics_for_spec_buffer(&implemented, spec_path(), "- [x] **AUTH-001**: x\n");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            found[0].code,
            Some(NumberOrString::String("coverage".into()))
        );
    }

    #[test]
    fn code_citations_alone_do_not_cover_an_implemented_spec() {
        let mut repo =
            repo_with_spec_and_citations("AUTH-001", SpecStatus::Implemented, &["src/auth.rs"]);
        repo.citations[0].kind = CitationKind::Code;
        let found = diagnostics_for_spec_buffer(&repo, spec_path(), "- [x] **AUTH-001**: x\n");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            found[0].code,
            Some(NumberOrString::String("coverage".into()))
        );
    }

    /// The buffer diagnostic and the workspace one for the same finding
    /// agree on code, severity and message, so opening a file changes only
    /// the range.
    fn assert_same(buffer: &[Diagnostic], core: &[lid_core::checks::Finding]) {
        use super::super::workspace_diagnostics::finding_to_diagnostic;
        assert_eq!(buffer.len(), 1, "{buffer:?}");
        assert_eq!(core.len(), 1, "{core:?}");
        let workspace = finding_to_diagnostic(&core[0]);
        assert_eq!(
            (&buffer[0].code, buffer[0].severity, &buffer[0].message),
            (&workspace.code, workspace.severity, &workspace.message)
        );
    }

    #[test]
    fn buffer_findings_match_the_core_checks() {
        use lid_core::checks::{Check, CoverageCheck, ReverseOrphanCheck, SpecStatusCountsCheck};
        let repo = repo_with_spec_and_citations("AUTH-001", SpecStatus::Implemented, &[]);
        assert_same(
            &diagnostics_for_spec_buffer(&repo, spec_path(), "- [x] **AUTH-001**: x\n"),
            &CoverageCheck.run(&repo),
        );

        for (status, line) in [
            (SpecStatus::Open, "- [ ] **AUTH-001**: x\n"),
            (SpecStatus::Deferred, "- [D] **AUTH-001**: x\n"),
        ] {
            let repo = repo_with_spec_and_citations("AUTH-001", status, &["tests/auth_test.rs"]);
            assert_same(
                &diagnostics_for_spec_buffer(&repo, spec_path(), line),
                &SpecStatusCountsCheck.run(&repo),
            );
        }

        let mut repo = repo_with_spec("AUTH-001");
        let src = Path::new("/repo/src/x.rs");
        repo.citations.push(SpecCitation {
            id: SpecId::parse("UNKNOWN-1").unwrap(),
            file: src.to_path_buf(),
            line: 1,
            kind: CitationKind::Code,
        });
        assert_same(
            &diagnostics_for_buffer(&repo, src, "// @spec UNKNOWN-1\n"),
            &ReverseOrphanCheck.run(&repo),
        );
    }

    #[test]
    fn checks_the_settings_leave_out_are_not_reported_from_the_buffer() {
        let mut repo = repo_with_spec_and_citations("AUTH-001", SpecStatus::Implemented, &[]);
        repo.index.settings.checks = vec!["dag".into()];
        let found = diagnostics_for_spec_buffer(&repo, spec_path(), "- [x] **AUTH-001**: x\n");
        assert!(found.is_empty(), "{found:?}");
        let found =
            diagnostics_for_buffer(&repo, Path::new("/repo/src/x.rs"), "// @spec UNKNOWN-1\n");
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn baselined_findings_are_not_reported_from_the_buffer() {
        use lid_core::baseline::Baseline;
        use lid_core::checks::{Check, CoverageCheck};
        let dir = tempfile::tempdir().unwrap();
        let mut repo = repo_with_spec_and_citations("AUTH-001", SpecStatus::Implemented, &[]);
        repo.root = dir.path().to_path_buf();
        let spec = repo.root.join("docs/intent/auth/auth-specs.md");
        repo.specs[0].path.clone_from(&spec);
        let baseline = Baseline::from_findings(&CoverageCheck.run(&repo), &repo.root);
        std::fs::write(
            repo.root.join("lid-baseline.json"),
            baseline.to_json().unwrap(),
        )
        .unwrap();
        repo.index.settings.baseline = Some("lid-baseline.json".into());
        let found = diagnostics_for_spec_buffer(&repo, &spec, "- [x] **AUTH-001**: x\n");
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn open_spec_without_citation_yields_no_diagnostic() {
        let repo = repo_with_spec_and_citations("AUTH-001", SpecStatus::Open, &[]);
        let text = "- [ ] **AUTH-001**: When the user logs in\n";
        let found = diagnostics_for_spec_buffer(&repo, spec_path(), text);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn non_spec_lines_are_ignored() {
        let repo = repo_with_spec_and_citations("AUTH-001", SpecStatus::Implemented, &[]);
        let text = "# EARS Specs: auth\n\n## Section\n\nsome prose\n";
        let found = diagnostics_for_spec_buffer(&repo, spec_path(), text);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn fenced_and_commented_examples_yield_no_diagnostic() {
        let repo = repo_with_spec_and_citations("AUTH-001", SpecStatus::Implemented, &[]);
        let text = "```\n- [x] **AUTH-001**: example\n```\n<!-- - [x] **AUTH-001**: old -->\n";
        let found = diagnostics_for_spec_buffer(&repo, spec_path(), text);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn spec_diagnostic_correct_line_number() {
        let repo = repo_with_spec_and_citations("AUTH-001", SpecStatus::Implemented, &[]);
        let text = "# Auth specs\n\n- [x] **AUTH-001**: text\n";
        let diags = diagnostics_for_spec_buffer(&repo, spec_path(), text);
        assert_eq!(diags[0].range.start.line, 2);
    }

    #[test]
    fn diagnostic_range_after_non_ascii_text_uses_utf16_columns() {
        let repo = repo_with_spec("AUTH-001");
        // `é` is 2 bytes and `—` is 3 bytes, each one UTF-16 unit.
        let diags =
            diagnostics_for_buffer(&repo, Path::new("src/x.rs"), "// é — @spec UNKNOWN-1\n");
        let r = diags[0].range;
        assert_eq!((r.start.character, r.end.character), (13, 22));
    }

    #[test]
    fn diagnostic_range_in_a_crlf_buffer_uses_utf16_columns() {
        let repo = repo_with_spec("AUTH-001");
        let diags =
            diagnostics_for_buffer(&repo, Path::new("src/x.rs"), "// é @spec UNKNOWN-1\r\n");
        let r = diags[0].range;
        assert_eq!((r.start.character, r.end.character), (11, 20));
    }

    #[test]
    fn spec_buffer_range_with_non_ascii_text_after_the_id() {
        let repo = repo_with_spec("AUTH-001");
        let diags =
            diagnostics_for_spec_buffer(&repo, spec_path(), "- [x] **AUTH-001**: café — text\n");
        let r = diags[0].range;
        assert_eq!((r.start.character, r.end.character), (8, 16));
    }

    #[test]
    fn a_buffer_inside_a_nested_lid_project_is_not_checked() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("tests/fixtures/inner");
        std::fs::create_dir_all(inner.join("docs/arrows")).unwrap();
        std::fs::write(inner.join("docs/arrows/index.yaml"), "schema_version: 1\n").unwrap();
        let mut repo = repo_with_spec("AUTH-001");
        repo.root = dir.path().to_path_buf();
        let path = inner.join("tests/t.rs");
        let diags = diagnostics_for_buffer(&repo, &path, "// @spec INNER-001\n");
        assert!(diags.is_empty(), "nested-project buffer flagged: {diags:?}");
        // The outer project's own files are still checked.
        let outer = dir.path().join("tests/t.rs");
        let diags = diagnostics_for_buffer(&repo, &outer, "// @spec INNER-001\n");
        assert_eq!(diags.len(), 1, "outer buffer not flagged: {diags:?}");
    }

    #[test]
    fn a_buffer_the_workspace_scan_leaves_out_is_not_checked() {
        let dir = tempfile::tempdir().unwrap();
        // `.gitignore` applies only inside a git repository.
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(".gitignore"), "dist/\n").unwrap();
        let mut repo = repo_with_spec("AUTH-001");
        repo.root = dir.path().to_path_buf();
        for rel in [".github/scripts/release.ts", "dist/app.js"] {
            let diags = diagnostics_for_buffer(&repo, &dir.path().join(rel), "// @spec NOPE-001\n");
            assert!(diags.is_empty(), "{rel} flagged: {diags:?}");
        }
        let diags =
            diagnostics_for_buffer(&repo, &dir.path().join("src/app.js"), "// @spec NOPE-001\n");
        assert_eq!(diags.len(), 1, "scanned buffer not flagged: {diags:?}");
    }
}
