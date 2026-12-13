//! `textDocument/semanticTokens/{full,range}`: LID highlighting from the
//! same parsers the checks use.
//!
//! - In every document, each `@spec` keyword is a `keyword` and each ID
//!   cited after it a `type`, found with `find_citation_lists_in_source_text`
//!   (as the source scanner does, so the editor shows exactly what the checks
//!   count: in a source file only a mention inside a comment, and in a JSON
//!   file none).
//! - In a `.json` buffer, each ID in a `spec_ids` array is a `type`, found
//!   with `find_spec_ids_citations`. The `"spec_ids"` key itself gets no
//!   token: it is an ordinary JSON key, which the editor already colours.
//! - In `*-specs.md` buffers, each spec line's status marker is an
//!   `enumMember` and its ID a `type` + `declaration`, found with
//!   `spec_line_matches` (so lines in fences and HTML comments are skipped).
//!
//! Every token carries the custom `lidSpec` modifier. Standard types mean
//! any theme colours them; the modifier lets clients map them back to the
//! LID colours (`semanticTokenScopes` in VS Code, a colours provider in
//! `IntelliJ`). Tokens depend only on the text, so no repo is needed.
//! Columns are UTF-16.

use std::path::Path;

use super::position::byte_range_to_lsp_range;
use lid_core::parse::markdown::spec_line_matches;
use lid_core::parse::source::{
    find_citation_lists_in_source_text, find_spec_ids_citations, is_json,
};
use tower_lsp::lsp_types::{
    Range, SemanticToken, SemanticTokenModifier, SemanticTokenType, SemanticTokens,
    SemanticTokensLegend,
};

const KEYWORD: u32 = 0;
const TYPE: u32 = 1;
const ENUM_MEMBER: u32 = 2;

const DECLARATION: u32 = 1 << 0;
const LID_SPEC: u32 = 1 << 1;

/// The modifier every LID token carries.
pub const LID_SPEC_MODIFIER: &str = "lidSpec";

/// Token types and modifiers, in the order the indices above refer to.
#[must_use]
pub fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: vec![
            SemanticTokenType::KEYWORD,
            SemanticTokenType::TYPE,
            SemanticTokenType::ENUM_MEMBER,
        ],
        token_modifiers: vec![
            SemanticTokenModifier::DECLARATION,
            SemanticTokenModifier::new(LID_SPEC_MODIFIER),
        ],
    }
}

/// A token in absolute coordinates, before delta encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RawToken {
    line: u32,
    start: u32,
    len: u32,
    ty: u32,
    mods: u32,
}

/// Every token in `text`, sorted by position, without overlaps.
/// `spec_buffer` adds the spec-line tokens of a `*-specs.md` file.
fn tokens_for(path: &Path, text: &str, spec_buffer: bool) -> Vec<RawToken> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut push = |line_idx: usize, bytes: &std::ops::Range<usize>, ty: u32, mods: u32| {
        let (Some(line), Ok(idx)) = (lines.get(line_idx), u32::try_from(line_idx)) else {
            return;
        };
        let r = byte_range_to_lsp_range(idx, line, bytes);
        out.push(RawToken {
            line: idx,
            start: r.start.character,
            len: r.end.character - r.start.character,
            ty,
            mods,
        });
    };
    for (idx, list) in find_citation_lists_in_source_text(path, text) {
        push(idx, &list.keyword, KEYWORD, LID_SPEC);
        for c in &list.ids {
            push(idx, &c.byte_range, TYPE, LID_SPEC);
        }
    }
    if is_json(path) {
        for c in find_spec_ids_citations(text) {
            push(c.line, &c.byte_range, TYPE, LID_SPEC);
        }
    }
    if spec_buffer {
        for (idx, m) in spec_line_matches(text) {
            push(idx, &m.marker_byte_range, ENUM_MEMBER, LID_SPEC);
            push(idx, &m.id_byte_range, TYPE, DECLARATION | LID_SPEC);
        }
    }
    out.sort_by_key(|t| (t.line, t.start));
    // A spec line's text may cite IDs too; keep the first token at a spot.
    let mut end = (0, 0);
    out.retain(|t| {
        let keep = (t.line, t.start) >= end;
        if keep {
            end = (t.line, t.start + t.len);
        }
        keep
    });
    out
}

/// LSP's relative encoding: each token's line and start as a delta from
/// the previous one (start only within the same line).
fn encode(tokens: &[RawToken]) -> Vec<SemanticToken> {
    let mut prev = (0, 0);
    tokens
        .iter()
        .map(|t| {
            let delta_line = t.line - prev.0;
            let delta_start = if delta_line == 0 {
                t.start - prev.1
            } else {
                t.start
            };
            prev = (t.line, t.start);
            SemanticToken {
                delta_line,
                delta_start,
                length: t.len,
                token_type: t.ty,
                token_modifiers_bitset: t.mods,
            }
        })
        .collect()
}

/// All tokens of the document.
#[must_use]
pub fn full(path: &Path, text: &str, spec_buffer: bool) -> SemanticTokens {
    SemanticTokens {
        result_id: None,
        data: encode(&tokens_for(path, text, spec_buffer)),
    }
}

/// The tokens on the lines `range` spans, encoded from the first of them.
#[must_use]
pub fn range(path: &Path, text: &str, spec_buffer: bool, range: Range) -> SemanticTokens {
    let kept: Vec<RawToken> = tokens_for(path, text, spec_buffer)
        .into_iter()
        .filter(|t| range.start.line <= t.line && t.line <= range.end.line)
        .collect();
    SemanticTokens {
        result_id: None,
        data: encode(&kept),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::path::PathBuf;

    use tower_lsp::lsp_types::Position;

    use super::*;

    /// (line, start, text of the token, type name, modifier names).
    type Decoded = (u32, u32, String, &'static str, Vec<&'static str>);

    fn decode(text: &str, data: &[SemanticToken]) -> Vec<Decoded> {
        let types = ["keyword", "type", "enumMember"];
        let mods = ["declaration", "lidSpec"];
        let lines: Vec<&str> = text.lines().collect();
        let (mut line, mut start) = (0, 0);
        data.iter()
            .map(|t| {
                if t.delta_line > 0 {
                    line += t.delta_line;
                    start = t.delta_start;
                } else {
                    start += t.delta_start;
                }
                let utf16: Vec<u16> = lines[line as usize].encode_utf16().collect();
                let s = String::from_utf16(&utf16[start as usize..(start + t.length) as usize])
                    .unwrap();
                let m = (0..mods.len())
                    .filter(|i| t.token_modifiers_bitset & (1 << i) != 0)
                    .map(|i| mods[i])
                    .collect();
                (line, start, s, types[t.token_type as usize], m)
            })
            .collect()
    }

    fn tok(line: u32, start: u32, s: &str, ty: &'static str, m: &[&'static str]) -> Decoded {
        (line, start, s.to_owned(), ty, m.to_vec())
    }

    fn fixture(rel: &str) -> String {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../extensions/test-fixtures/lid-project")
            .join(rel);
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn legend_matches_the_indices() {
        let l = legend();
        assert_eq!(l.token_types[KEYWORD as usize], SemanticTokenType::KEYWORD);
        assert_eq!(l.token_types[TYPE as usize], SemanticTokenType::TYPE);
        assert_eq!(
            l.token_types[ENUM_MEMBER as usize],
            SemanticTokenType::ENUM_MEMBER
        );
        assert_eq!(l.token_modifiers[0], SemanticTokenModifier::DECLARATION);
        assert_eq!(l.token_modifiers[1].as_str(), "lidSpec");
    }

    #[test]
    fn comma_list_whitespace_list_and_prose_after_the_list() {
        let text = "fn a() {}\n// @spec AUTH-001, AUTH-002\n/* @spec A-1 B-2 — see SHA-256 */\n";
        let got = decode(text, &full(Path::new("src/x.rs"), text, false).data);
        let l = &["lidSpec"];
        assert_eq!(
            got,
            vec![
                tok(1, 3, "@spec", "keyword", l),
                tok(1, 9, "AUTH-001", "type", l),
                tok(1, 19, "AUTH-002", "type", l),
                tok(2, 3, "@spec", "keyword", l),
                tok(2, 9, "A-1", "type", l),
                tok(2, 13, "B-2", "type", l),
            ]
        );
    }

    #[test]
    fn mentions_inside_string_literals_are_not_highlighted() {
        let text = "let s = \"@spec A-1\"; // @spec B-2\n";
        let got = decode(
            text,
            &full(std::path::Path::new("src/x.rs"), text, false).data,
        );
        let l = &["lidSpec"];
        assert_eq!(
            got,
            vec![
                tok(0, 24, "@spec", "keyword", l),
                tok(0, 30, "B-2", "type", l)
            ]
        );
    }

    #[test]
    fn multi_line_string_hides_its_spec_lines() {
        let text = "let s = r#\"\n// @spec A-001\n\"#;\n// @spec A-002\n";
        let got = decode(text, &full(Path::new("src/a.rs"), text, false).data);
        let l = &["lidSpec"];
        assert_eq!(
            got,
            vec![
                tok(3, 3, "@spec", "keyword", l),
                tok(3, 9, "A-002", "type", l)
            ]
        );
    }

    #[test]
    fn columns_are_utf16() {
        let text = "// é — 😀 @spec A-001\n";
        let got = decode(text, &full(Path::new("src/x.rs"), text, false).data);
        assert_eq!(
            got,
            vec![
                tok(0, 10, "@spec", "keyword", &["lidSpec"]),
                tok(0, 16, "A-001", "type", &["lidSpec"]),
            ]
        );
    }

    #[test]
    fn fixture_session_rs_marks_every_cited_id() {
        let text = fixture("src/session.rs");
        let got = decode(&text, &full(Path::new("src/session.rs"), &text, false).data);
        let ids: Vec<&str> = got
            .iter()
            .filter(|t| t.3 == "type")
            .map(|t| t.2.as_str())
            .collect();
        assert!(
            ids.contains(&"AUTH-001") && ids.contains(&"AUTH-002"),
            "{got:?}"
        );
        assert!(got.iter().any(|t| t.3 == "keyword" && t.2 == "@spec"));
    }

    #[test]
    fn spec_file_marks_markers_and_declared_ids() {
        let text = fixture("docs/intent/auth/auth-specs.md");
        let got = decode(
            &text,
            &full(Path::new("docs/intent/auth/auth-specs.md"), &text, true).data,
        );
        let markers: Vec<&str> = got
            .iter()
            .filter(|t| t.3 == "enumMember")
            .map(|t| t.2.as_str())
            .collect();
        assert_eq!(markers, vec!["x", " ", "D", "x"]);
        let decls: Vec<&str> = got
            .iter()
            .filter(|t| t.3 == "type" && t.4.contains(&"declaration"))
            .map(|t| t.2.as_str())
            .collect();
        assert_eq!(decls, vec!["AUTH-001", "AUTH-002", "AUTH-003", "AUTH-004"]);
        assert_eq!(got[0].0, 5);
        assert_eq!(got[0].1, 3);
    }

    #[test]
    fn fenced_spec_lines_and_non_spec_buffers_get_no_spec_tokens() {
        let text = "# x\n```\n- [x] **AUTH-001**: a\n```\n- [ ] **AUTH-002**: b\n";
        let got = decode(text, &full(Path::new("docs/x-specs.md"), text, true).data);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got.iter().all(|t| t.0 == 4));
        assert_eq!(full(Path::new("docs/x-specs.md"), text, false).data, vec![]);
    }

    #[test]
    fn spec_line_citing_an_id_keeps_both_without_overlap() {
        let text = "- [x] **AUTH-001**: uses @spec AUTH-002\n";
        let got = decode(text, &full(Path::new("docs/x-specs.md"), text, true).data);
        let names: Vec<&str> = got.iter().map(|t| t.2.as_str()).collect();
        assert_eq!(names, vec!["x", "AUTH-001", "@spec", "AUTH-002"]);
    }

    #[test]
    fn range_keeps_only_the_requested_lines_and_restarts_the_deltas() {
        let text = "// @spec A-1\n\n// @spec B-2\n// @spec C-3\n";
        let r = Range {
            start: Position {
                line: 2,
                character: 0,
            },
            end: Position {
                line: 2,
                character: 12,
            },
        };
        let data = range(Path::new("src/x.rs"), text, false, r).data;
        assert_eq!(data[0].delta_line, 2);
        assert_eq!(data[0].delta_start, 3);
        let got = decode(text, &data);
        assert_eq!(
            got.iter().map(|t| t.2.as_str()).collect::<Vec<_>>(),
            vec!["@spec", "B-2"]
        );
    }

    #[test]
    fn range_spanning_lines_keeps_every_line_in_it() {
        let text = "// @spec A-1\n// @spec B-2\n// @spec C-3\n// @spec D-4\n";
        let r = Range {
            start: Position {
                line: 1,
                character: 0,
            },
            end: Position {
                line: 2,
                character: 12,
            },
        };
        let data = range(Path::new("src/x.rs"), text, false, r).data;
        let got = decode(text, &data);
        assert_eq!(
            got.iter().map(|t| t.2.as_str()).collect::<Vec<_>>(),
            vec!["@spec", "B-2", "@spec", "C-3"]
        );
    }

    #[test]
    fn encoding_round_trips() {
        let text = "// @spec A-1, A-2\nx\n  // @spec B-3\n";
        let tokens = tokens_for(Path::new("src/x.rs"), text, false);
        let decoded = decode(text, &encode(&tokens));
        let back: Vec<(u32, u32, u32)> = decoded
            .iter()
            .map(|t| (t.0, t.1, u32::try_from(t.2.len()).unwrap()))
            .collect();
        let orig: Vec<(u32, u32, u32)> = tokens.iter().map(|t| (t.line, t.start, t.len)).collect();
        assert_eq!(back, orig);
    }
}
