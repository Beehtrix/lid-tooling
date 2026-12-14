//! Segment IDs inside `docs/arrows/index.yaml`: definition, references and
//! hover.
//!
//! Positions come from [`index_spans`] on the open buffer, so unsaved edits
//! work. A cursor anywhere on a segment key or on a mention (`blocks`,
//! `blockedBy`, `children`, `parent`, `merged_into`, a taxonomy group),
//! both ends included, names that segment. Hover also reads the repo
//! snapshot for the segment's status, spec counts and notes.

use std::fmt::Write as _;

use super::position::{byte_range_to_lsp_range, line_and_cursor};
use lid_core::LidRepo;
use lid_core::parse::index_spans::{IndexSpans, Span, index_spans};
use tower_lsp::lsp_types::{
    Hover, HoverContents, Location, MarkupContent, MarkupKind, Position, Range, Url,
};

/// The LSP range of `span` in `text`.
pub(crate) fn span_range(text: &str, span: &Span) -> Option<Range> {
    let line = text.lines().nth(span.line)?;
    Some(byte_range_to_lsp_range(
        u32::try_from(span.line).ok()?,
        line,
        &(span.start..span.end),
    ))
}

/// The segment ID under `position`, with the span it was found in.
fn id_at<'a>(spans: &'a IndexSpans, text: &str, position: Position) -> Option<(&'a str, Span)> {
    let (_, col) = line_and_cursor(text, position)?;
    spans.id_at(usize::try_from(position.line).ok()?, col)
}

/// The key of the segment under `position`, in the same buffer.
#[must_use]
pub fn definition_in_index(uri: &Url, text: &str, position: Position) -> Option<Location> {
    let spans = index_spans(text);
    let (id, _) = id_at(&spans, text, position)?;
    let key = spans.segment(id)?.key;
    Some(Location {
        uri: uri.clone(),
        range: span_range(text, &key)?,
    })
}

/// Every mention of the segment under `position`, and its key when
/// `include_declaration`.
#[must_use]
pub fn references_in_index(
    uri: &Url,
    text: &str,
    position: Position,
    include_declaration: bool,
) -> Option<Vec<Location>> {
    let spans = index_spans(text);
    let (id, _) = id_at(&spans, text, position)?;
    let key = spans
        .segment(id)
        .filter(|_| include_declaration)
        .map(|s| s.key);
    let mentions = spans.refs.iter().filter(|r| r.id == id).map(|r| r.span);
    Some(
        key.into_iter()
            .chain(mentions)
            .filter_map(|s| {
                Some(Location {
                    uri: uri.clone(),
                    range: span_range(text, &s)?,
                })
            })
            .collect(),
    )
}

/// Status, spec counts and notes of the segment under `position`, from the
/// repo snapshot. `None` for a segment the snapshot does not know yet.
#[must_use]
pub fn hover_in_index(repo: &LidRepo, text: &str, position: Position) -> Option<Hover> {
    let spans = index_spans(text);
    let (id, span) = id_at(&spans, text, position)?;
    let segment = repo
        .index
        .arrows
        .iter()
        .find(|(k, _)| k.as_str() == id)
        .map(|(_, s)| s)?;
    let mut md = format!("**{id}** — {}\n\n", segment.status);
    match repo.segment_spec_file(id) {
        Some(f) => {
            let c = f.status_counts();
            let _ = writeln!(
                md,
                "{} implemented · {} open · {} deferred",
                c.implemented, c.open, c.deferred
            );
        }
        None => {
            let _ = writeln!(md, "no `{id}-specs.md`");
        }
    }
    for (label, note) in [("next", &segment.next), ("drift", &segment.drift)] {
        if let Some(n) = note.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            let _ = write!(md, "\n**{label}:** {n}\n");
        }
    }
    Some(Hover {
        contents: HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value: md,
        }),
        range: span_range(text, &span),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use lid_core::model::{Segment, SegmentId, SpecFile, SpecLine, SpecStatus, Status};
    use lid_core::{ArrowIndex, SpecId, Unmapped};

    use super::*;

    const INDEX: &str = "\
schema_version: 2
arrows:
  auth:
    status: MAPPED
    detail: auth.md
    blocks: [billing]
    blockedBy: []
  billing:
    status: PARTIAL
    detail: billing.md
    blocks: []
    blockedBy: [auth]
";

    fn uri() -> Url {
        Url::from_file_path("/r/docs/arrows/index.yaml").unwrap()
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

    #[test]
    fn definition_on_a_mention_goes_to_the_key() {
        // "    blocks: [billing]": billing at 13..20.
        for ch in [13, 16, 20] {
            let loc = definition_in_index(&uri(), INDEX, pos(5, ch)).unwrap();
            assert_eq!(loc.range, range(7, 2, 9));
            assert_eq!(loc.uri, uri());
        }
        assert!(definition_in_index(&uri(), INDEX, pos(5, 12)).is_none());
    }

    #[test]
    fn definition_on_the_key_is_the_key() {
        let loc = definition_in_index(&uri(), INDEX, pos(2, 3)).unwrap();
        assert_eq!(loc.range, range(2, 2, 6));
    }

    #[test]
    fn references_list_mentions_and_the_key_on_request() {
        let refs = references_in_index(&uri(), INDEX, pos(2, 3), false).unwrap();
        assert_eq!(
            refs.iter().map(|l| l.range).collect::<Vec<_>>(),
            vec![range(11, 16, 20)]
        );
        let refs = references_in_index(&uri(), INDEX, pos(11, 17), true).unwrap();
        assert_eq!(
            refs.iter().map(|l| l.range).collect::<Vec<_>>(),
            vec![range(2, 2, 6), range(11, 16, 20)]
        );
    }

    fn repo() -> LidRepo {
        let seg = |status, next: Option<&str>, drift: Option<&str>| Segment {
            status,
            sampled: None,
            audited: None,
            audited_sha: None,
            parent: None,
            detail: PathBuf::from("x.md"),
            blocks: vec![],
            blocked_by: vec![],
            children: vec![],
            next: next.map(str::to_owned),
            drift: drift.map(str::to_owned),
            merged_into: None,
        };
        let mut arrows = BTreeMap::new();
        arrows.insert(
            SegmentId::parse("auth").unwrap(),
            seg(Status::Mapped, Some("Add MFA"), None),
        );
        arrows.insert(
            SegmentId::parse("billing").unwrap(),
            seg(Status::Partial, None, Some("Refunds missing")),
        );
        let line = |id: &str, status| SpecLine {
            id: SpecId::parse(id).unwrap(),
            status,
            text: "t".into(),
            line: 1,
        };
        LidRepo {
            root_hld: None,
            skipped: Vec::new(),
            root: PathBuf::from("/r"),
            index: ArrowIndex {
                problems: Vec::new(),
                settings: lid_core::model::Settings::default(),
                schema_version: 2,
                last_updated: None,
                taxonomy: BTreeMap::new(),
                arrows,
                unmapped: Unmapped::default(),
            },
            specs: vec![SpecFile {
                path: PathBuf::from("/r/docs/intent/auth/auth-specs.md"),
                specs: vec![
                    line("AUTH-001", SpecStatus::Implemented),
                    line("AUTH-002", SpecStatus::Open),
                    line("AUTH-003", SpecStatus::Deferred),
                    line("AUTH-004", SpecStatus::Implemented),
                ],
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

    fn hover_text(h: &Hover) -> &str {
        let HoverContents::Markup(m) = &h.contents else {
            panic!("expected markup");
        };
        &m.value
    }

    #[test]
    fn hover_shows_status_counts_and_notes() {
        let h = hover_in_index(&repo(), INDEX, pos(2, 2)).unwrap();
        let text = hover_text(&h);
        assert!(text.contains("**auth** — MAPPED"), "{text}");
        assert!(
            text.contains("2 implemented · 1 open · 1 deferred"),
            "{text}"
        );
        assert!(text.contains("**next:** Add MFA"), "{text}");
        assert!(!text.contains("drift"), "{text}");
        assert_eq!(h.range, Some(range(2, 2, 6)));

        let h = hover_in_index(&repo(), INDEX, pos(5, 14)).unwrap();
        let text = hover_text(&h);
        assert!(text.contains("**billing** — PARTIAL"), "{text}");
        assert!(text.contains("no `billing-specs.md`"), "{text}");
        assert!(text.contains("**drift:** Refunds missing"), "{text}");
    }

    #[test]
    fn hover_on_an_unknown_segment_is_none() {
        let text = format!("{INDEX}  reports:\n    status: UNMAPPED\n");
        assert!(hover_in_index(&repo(), &text, pos(12, 3)).is_none());
        assert!(hover_in_index(&repo(), INDEX, pos(3, 6)).is_none());
    }
}
