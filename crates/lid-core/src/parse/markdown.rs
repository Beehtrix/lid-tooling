//! Markdown parsers for LID artifacts.
//!
//! The methodology's structured artifacts (EARS spec files, arrow docs,
//! LLDs) all live in Markdown with conventional patterns rather than a
//! formal grammar. The approach per artifact:
//!
//! - **EARS spec files** (`parse_spec_file`): line-level regex scanner.
//!   Spec lines require 1-based line numbers for LSP hover and the `[D]`
//!   deferred marker isn't a `CommonMark` task-list item, so staying at the
//!   line level is simpler and more precise. Lines inside fenced code
//!   blocks and HTML comment blocks are skipped: they are examples or
//!   commented-out text, not definitions.
//! - **Arrow detail docs** (`parse_arrow_doc`): `pulldown-cmark` event
//!   stream. Section trees (`## References` / `### LLD`) need structural
//!   heading detection that is fragile with prefix matching.
//! - **LLD design docs** (`parse_lld`): `pulldown-cmark` event stream with
//!   `ENABLE_TABLES`. GFM table parsing handles column alignment, escaped
//!   pipes in cells, and varying column counts correctly.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use regex::Regex;

use crate::error::{LidError, Result};
use crate::model::{
    ArrowDoc, ArrowReferences, DecisionDoc, DecisionRow, DecisionScope, LldDoc, MalformedSpecLine,
    MalformedSpecReason, SpecFile, SpecId, SpecLine, SpecStatus, reference_section,
};

/// Matches `- [x] **AUTH-001**: text` and its `[ ]`/`[D]` variants.
///
/// The captured ID shape mirrors the anchored pattern in `SpecId::parse`
/// (uppercase start, optional uppercase/digit body, then one-or-more
/// `-SEGMENT` groups). The digit-presence post-filter still runs inside
/// `SpecId::parse`.
#[allow(clippy::expect_used)] // constant pattern; compilation is infallible
static SPEC_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^- (?:\[(?P<m>[ xD])\]|`\[(?P<bm>[ xD])\]`) \*\*(?P<id>[A-Z][A-Z0-9]*(?:-[A-Z0-9]+)+)\*\*: (?P<text>.+)$")
        .expect("SPEC_LINE_RE compiles")
});

/// Matches a line meant as a spec that [`SPEC_LINE_RE`] may reject: any
/// indent, bullet and gaps, a marker of at most one character, an ID-shaped
/// bold token in either case with an optional colon inside the bold, then
/// anything. [`classify_near_miss`] narrows it further.
#[allow(clippy::expect_used)] // constant pattern; compilation is infallible
static SPEC_SHAPED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?P<indent>\s*)(?P<bullet>[-*+])(?P<gap>\s*)`?\[(?P<marker>[^\]]?)\]`?\s*\*\*\s*(?P<id>[A-Za-z][A-Za-z0-9]*(?:-[A-Za-z0-9]+)+)(?P<colon>:?)\s*\*\*(?P<rest>.*)$",
    )
    .expect("SPEC_SHAPED_RE compiles")
});

/// A spec line whose ID is not in bold: `- [x] AUTH-001: text`.
#[allow(clippy::expect_used)] // constant pattern; compilation is infallible
static UNBOLD_SPEC_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^- \[[ xD]\] (?P<id>[A-Z][A-Z0-9]*(?:-[A-Z0-9]+)+): \S")
        .expect("UNBOLD_SPEC_RE compiles")
});

/// Whether a spec-shaped label that is not a valid spec line is still meant
/// as a spec ID: it is all upper or all lower case, and either ends in an
/// all-digit segment (`core-040`) or starts with one of `prefixes`, the
/// file's prefixes, followed by `-` (`CORE-ABC` in a `CORE` file), compared
/// case-insensitively. Task-list labels such as `**Follow-up**`,
/// `**Phase-1a**`, `**e2e-tests**` or `**TODO-NEXT**` are not.
fn meant_as_spec_id(label: &str, prefixes: &[String]) -> bool {
    let upper = !label.bytes().any(|b| b.is_ascii_lowercase());
    let lower = !label.bytes().any(|b| b.is_ascii_uppercase());
    if !(upper || lower) {
        return false;
    }
    let numeric_tail = label
        .rsplit('-')
        .next()
        .is_some_and(|tail| !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()));
    numeric_tail
        || prefixes.iter().any(|p| {
            label.as_bytes().get(p.len()) == Some(&b'-')
                && label
                    .get(..p.len())
                    .is_some_and(|head| head.eq_ignore_ascii_case(p))
        })
}

/// The prefixes a spec file's IDs are expected to start with, as far as the
/// file alone tells: its frontmatter `prefix:`, and the one its folders
/// under `docs/intent/` imply (`docs/intent/auth/` gives `AUTH`).
fn file_prefixes(declared: Option<&str>, path: &Path) -> Vec<String> {
    let mut out: Vec<String> = declared
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .into_iter()
        .collect();
    let parts: Vec<&str> = path
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    if let Some(at) = parts
        .windows(2)
        .rposition(|w| w == ["docs", "intent"])
        .map(|i| i + 2)
        && at < parts.len()
    {
        out.push(parts[at..].join("-").to_uppercase());
    }
    out
}

/// Why `line`, which [`SPEC_LINE_RE`] rejected, is still meant as a spec,
/// or `None` when it is not (see [`meant_as_spec_id`]; `prefixes` are the
/// file's). An unbolded label is matched only in upper case, right after
/// the marker and followed by `: ` and text, and then any such label meant
/// as an ID is reported, acronyms included (`- [ ] UTF-8: …`): the author
/// rewords it to keep it ordinary text. The branches run in precedence
/// order: the first reason that applies is the one reported.
fn classify_near_miss(line: &str, prefixes: &[String]) -> Option<MalformedSpecReason> {
    use MalformedSpecReason as R;
    let Some(caps) = SPEC_SHAPED_RE.captures(line) else {
        let id = &UNBOLD_SPEC_RE.captures(line)?["id"];
        return meant_as_spec_id(id, prefixes).then(|| R::IdNotBold { id: id.to_owned() });
    };
    let id = &caps["id"];
    if !meant_as_spec_id(id, prefixes) {
        return None;
    }
    let upper = !id.bytes().any(|b| b.is_ascii_lowercase());
    let bullet = &caps["bullet"];
    let marker = &caps["marker"];
    Some(if !caps["indent"].is_empty() {
        R::Indented
    } else if bullet != "-" {
        R::WrongBullet {
            bullet: bullet.chars().next()?,
        }
    } else if caps["gap"].is_empty() {
        R::NoSpaceAfterBullet
    } else if !matches!(marker, " " | "x" | "D") {
        // The markers SPEC_LINE_RE accepts.
        R::BadMarker {
            marker: marker.to_owned(),
        }
    } else if !upper {
        R::LowercaseId { id: id.to_owned() }
    } else if !caps["colon"].is_empty() {
        R::ColonInsideBold
    } else if !caps["rest"].starts_with(':') {
        R::NoColonAfterId
    } else {
        R::NotCanonical
    })
}

/// Matches `**LLD**: docs/llds/...md` header line.
#[allow(clippy::expect_used)]
static LLD_HEADER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\*\*LLD\*\*:\s+(.+?)\s*$").expect("LLD_HEADER_RE compiles"));

/// Matches the `**Implementing artifacts**:` header line; the bullet list
/// follows on subsequent lines.
#[allow(clippy::expect_used)]
static IMPL_ARTIFACTS_HEADER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\*\*Implementing artifacts\*\*:\s*$").expect("IMPL_ARTIFACTS_HEADER_RE compiles")
});

/// Matches `- path/to/file` after stripping the marker.
#[allow(clippy::expect_used)]
static BULLET_LINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^- (.+?)\s*$").expect("BULLET_LINE_RE compiles"));

/// The paths in an implementing-artifacts bullet: each code span that looks
/// like a path when it has spans, as in a labelled bullet listing several
/// files, else the whole bullet.
fn artifact_paths(item: &str) -> impl Iterator<Item = &str> {
    let spans: Vec<&str> = item
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let has_spans = !spans.is_empty();
    // Spans that are prose (`clubs.members.*`, `@spec X-001`) are not paths.
    let spans: Vec<&str> = spans.into_iter().filter(|s| looks_like_path(s)).collect();
    let whole = (!has_spans).then_some(item);
    spans.into_iter().chain(whole)
}

/// One spec-shaped line, parsed from a single source-file line. Used
/// by the LSP server to identify when the cursor is positioned on a
/// spec definition (`- [x] **AUTH-001**: …`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecLineMatch {
    pub id: SpecId,
    pub status: SpecStatus,
    pub text: String,
    /// Byte range of the spec ID within the source line (without the
    /// surrounding `**`).
    pub id_byte_range: std::ops::Range<usize>,
    /// Byte range of the one-character status marker inside `[ ]`: `3..4`
    /// for `- [x]`, `4..5` for ``- `[x]` `` (3 more behind a leading BOM).
    pub marker_byte_range: std::ops::Range<usize>,
    /// The marker is written in backticks (``- `[x]` **ID**: ``), the form
    /// upstream LID's own specs use. Rewrites keep it.
    pub backticks: bool,
}

/// Parse a single line and return the spec it defines, if any.
///
/// Returns `None` when the line isn't spec-shaped or when the captured
/// ID fails `SpecId::parse` (e.g. `A-Z` has no digit). The handler
/// callers in `lid-lsp` use this to position-test the cursor against
/// the `**SPEC-ID**` span.
#[must_use]
pub fn find_spec_line_match(line: &str) -> Option<SpecLineMatch> {
    // A BOM can precede line 1's spec; ranges still index `line` itself.
    let body = super::strip_bom(line);
    let bom = line.len() - body.len();
    let caps = SPEC_LINE_RE.captures(body)?;
    let id_match = caps.name("id")?;
    let marker = marker_of(&caps)?;
    let id = SpecId::parse(id_match.as_str()).ok()?;
    let status = match marker.as_str() {
        "x" => SpecStatus::Implemented,
        "D" => SpecStatus::Deferred,
        " " => SpecStatus::Open,
        _ => return None,
    };
    Some(SpecLineMatch {
        id,
        status,
        text: caps["text"].to_owned(),
        id_byte_range: bom + id_match.start()..bom + id_match.end(),
        marker_byte_range: bom + marker.start()..bom + marker.end(),
        backticks: caps.name("bm").is_some(),
    })
}

/// The `prefix:` value of `content`'s leading `---` frontmatter block, or
/// `None` when there is no such block, no `prefix:` in it, or the value is
/// blank. A `prefix:` line outside the block does not count; of repeated
/// `prefix:` keys the last wins, as in [`parse_spec_file`].
#[must_use]
pub fn frontmatter_prefix(content: &str) -> Option<String> {
    frontmatter_value(content, "prefix")
}

/// The value of `key:` in `content`'s leading `---` frontmatter block, under
/// the same rules as [`frontmatter_prefix`].
#[must_use]
pub(crate) fn frontmatter_value(content: &str, key: &str) -> Option<String> {
    let mut lines = super::strip_bom(content).lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    let tag = format!("{key}:");
    lines
        .take_while(|l| l.trim() != "---")
        .filter_map(|l| l.strip_prefix(tag.as_str()))
        .last()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

/// How to keep `content`'s `next:` frontmatter mark above the number of `id`
/// once `id` is added: the 0-based index of the `next:` line to replace and
/// its new text, without the line ending. `Ok(None)` when nothing changes:
/// no mark (read as [`frontmatter_prefix`] reads `prefix:`), a mark already above the
/// number, or an ID without a numeric tail. Shared by `lid_add_spec` and the
/// LSP quick fix so both writers raise the mark the same way.
///
/// # Errors
/// The mark's value when it is not a whole number, so a writer refuses
/// rather than overwriting a high-water mark it cannot read.
pub fn raised_next_line(
    content: &str,
    id: &SpecId,
) -> std::result::Result<Option<(usize, String)>, String> {
    let Some(n) = id
        .as_str()
        .rsplit_once('-')
        .and_then(|(_, digits)| digits.parse::<u64>().ok())
    else {
        return Ok(None);
    };
    let mut lines = super::strip_bom(content).lines().enumerate();
    if lines.next().is_none_or(|(_, l)| l.trim() != "---") {
        return Ok(None);
    }
    let Some((idx, value)) = lines
        .take_while(|(_, l)| l.trim() != "---")
        .filter_map(|(i, l)| l.strip_prefix("next:").map(|v| (i, v.trim())))
        .last()
        .filter(|(_, v)| !v.is_empty())
    else {
        return Ok(None);
    };
    match value.parse::<u64>() {
        Ok(current) if current > n => Ok(None),
        Ok(_) => Ok(Some((idx, format!("next: {}", n + 1)))),
        Err(_) => Err(value.to_owned()),
    }
}

/// Every spec line in `content` that Markdown renders as content, with its
/// 0-based line index.
///
/// Lines inside fenced code blocks and HTML comment blocks are skipped:
/// they are examples or commented-out text, not definitions. Use this for
/// whole-document scans; [`find_spec_line_match`] sees one line and cannot
/// tell whether it sits inside a fence.
pub fn spec_line_matches(content: &str) -> impl Iterator<Item = (usize, SpecLineMatch)> + '_ {
    // The mask is computed BOM-free so frontmatter and a line-1 fence are
    // recognised as discovery sees them; stripping keeps line indices.
    let hidden = hidden_lines(super::strip_bom(content));
    content
        .lines()
        .enumerate()
        .filter(move |(idx, _)| !hidden[*idx])
        .filter_map(|(idx, line)| find_spec_line_match(line).map(|m| (idx, m)))
}

/// The spec line at 0-based line `idx` of `content`, or `None` when that
/// line is not one or sits inside a fence or HTML comment, as in
/// [`spec_line_matches`]. Use this for cursor lookups.
#[must_use]
pub fn spec_line_match_at(content: &str, idx: usize) -> Option<SpecLineMatch> {
    spec_line_matches(content)
        .find(|(i, _)| *i == idx)
        .map(|(_, m)| m)
}

/// An open block that hides the lines it spans.
enum OpenBlock {
    Fence { ch: char, len: usize, start: usize },
    Comment { start: usize },
}

/// Mark each line of `content` (indexed like `content.lines()`) that lies
/// inside a fenced code block or an HTML comment block, delimiters
/// included.
///
/// An opener never closed before end of file hides nothing and is read
/// as plain text, so scanning resumes on the line after it: one stray
/// fence must neither drop every spec after it nor unmask the blocks that
/// follow. A leading YAML frontmatter block is skipped, so a fence or
/// `<!--` inside a YAML value cannot pair with one in the body.
pub(crate) fn hidden_lines(content: &str) -> Vec<bool> {
    let lines: Vec<&str> = content.lines().collect();
    let mut hidden = vec![false; lines.len()];
    let mut open: Option<OpenBlock> = None;
    let mut idx = frontmatter_len(&lines);
    // Once an opener reaches end of file unclosed, a later opener its
    // closers would also close cannot close either: it is plain text at
    // once, so no line is rescanned more than once per such opener kind.
    let mut comment_unclosed = false;
    let mut fence_unclosed: [Option<usize>; 2] = [None, None];
    let fence_slot = |ch: char| usize::from(ch == '~');

    loop {
        let Some(line) = lines.get(idx) else {
            match open.take() {
                Some(OpenBlock::Fence { ch, len, start }) => {
                    let min = &mut fence_unclosed[fence_slot(ch)];
                    *min = Some(min.map_or(len, |m| m.min(len)));
                    idx = start + 1;
                    continue;
                }
                Some(OpenBlock::Comment { start }) => {
                    comment_unclosed = true;
                    idx = start + 1;
                    continue;
                }
                None => break,
            }
        };
        let trimmed = line.trim_start();
        match open {
            None => {
                if let Some((ch, len)) = fence_opener(trimmed) {
                    if fence_unclosed[fence_slot(ch)].is_some_and(|m| len >= m) {
                        idx += 1;
                        continue;
                    }
                    open = Some(OpenBlock::Fence {
                        ch,
                        len,
                        start: idx,
                    });
                } else if let Some(rest) = trimmed.strip_prefix("<!--") {
                    // `<!-->` and `<!--->` are complete, empty comments.
                    if rest.contains("-->") || rest.starts_with('>') || rest.starts_with("->") {
                        hidden[idx] = true;
                    } else if !comment_unclosed {
                        open = Some(OpenBlock::Comment { start: idx });
                    }
                }
            }
            Some(OpenBlock::Fence { ch, len, start }) => {
                if closes_fence(trimmed, ch, len) {
                    hidden[start..=idx].fill(true);
                    open = None;
                }
            }
            Some(OpenBlock::Comment { start }) => {
                if line.contains("-->") {
                    hidden[start..=idx].fill(true);
                    open = None;
                }
            }
        }
        idx += 1;
    }
    hidden
}

/// Number of lines taken by a YAML frontmatter block at the start of the
/// file, delimiters included, matching how `parse_spec_file` reads it: the
/// first line trims to `---` and the block runs to the next such line (or
/// to end of file when unclosed). Zero without frontmatter.
fn frontmatter_len(lines: &[&str]) -> usize {
    if lines.first().is_none_or(|l| l.trim() != "---") {
        return 0;
    }
    lines[1..]
        .iter()
        .position(|l| l.trim() == "---")
        .map_or(lines.len(), |close| close + 2)
}

/// The fence character and run length if `trimmed` opens a fenced code
/// block: three or more backticks or tildes. A backtick fence's info
/// string may not contain a backtick, so inline code such as
/// ```` ```x``` ```` does not open a fence.
fn fence_opener(trimmed: &str) -> Option<(char, usize)> {
    let ch = trimmed.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let len = trimmed.chars().take_while(|c| *c == ch).count();
    if len < 3 {
        return None;
    }
    if ch == '`' && trimmed[len..].contains('`') {
        return None;
    }
    Some((ch, len))
}

/// Whether `trimmed` closes a fence opened with `len` × `ch`: at least as
/// many of the same character, followed only by whitespace.
fn closes_fence(trimmed: &str, ch: char, len: usize) -> bool {
    let run = trimmed.chars().take_while(|c| *c == ch).count();
    run >= len && trimmed[run * ch.len_utf8()..].trim().is_empty()
}

/// Replace the status marker on the line that defines `spec_id`.
///
/// Returns the updated file content, or `None` if `spec_id` is not found.
/// Spec lines inside fenced code blocks and HTML comments are not
/// definitions and are left unchanged.
#[must_use]
pub fn update_spec_status_in_text(
    content: &str,
    spec_id: &SpecId,
    new_status: SpecStatus,
) -> Option<String> {
    replace_definition_line(content, spec_id, |m| {
        render_spec_line_as(&m.id, new_status, &m.text, m.backticks)
    })
}

/// Replace the text on the line that defines `spec_id`, preserving its status marker.
///
/// Returns the updated file content, or `None` if `spec_id` is not found.
/// Spec lines inside fenced code blocks and HTML comments are not
/// definitions and are left unchanged.
#[must_use]
pub fn update_spec_text_in_text(content: &str, spec_id: &SpecId, new_text: &str) -> Option<String> {
    replace_definition_line(content, spec_id, |m| {
        render_spec_line_as(&m.id, m.status, new_text, m.backticks)
    })
}

/// A spec line, `- [<marker>] **<id>**: <text>`, without a trailing newline.
/// The one format every tool writes.
#[must_use]
pub fn render_spec_line(id: &SpecId, status: SpecStatus, text: &str) -> String {
    render_spec_line_as(id, status, text, false)
}

/// [`render_spec_line`], with the marker in backticks (`` - `[x]` **ID**: ``)
/// when `backticks`, so a rewrite keeps the form the file uses.
#[must_use]
pub(crate) fn render_spec_line_as(
    id: &SpecId,
    status: SpecStatus,
    text: &str,
    backticks: bool,
) -> String {
    let marker = format!("[{}]", status_marker(status));
    let marker = if backticks {
        format!("`{marker}`")
    } else {
        marker
    };
    format!("- {marker} **{}**: {text}", id.as_str())
}

/// The status marker of a [`SPEC_LINE_RE`] match, in either form.
fn marker_of<'h>(caps: &regex::Captures<'h>) -> Option<regex::Match<'h>> {
    caps.name("m").or_else(|| caps.name("bm"))
}

/// How to append `line` as the last line of `content`: insert the returned
/// text at the **end** of the returned 0-based line. That line is the empty
/// one after a trailing newline (or line 0 of an empty file), where the text
/// is `line` plus a newline. When `content` lacks a trailing newline, it is
/// the last line and the text starts with the missing newline. The newline
/// is `\r\n` when `content` already uses it, so a CRLF file stays CRLF. A
/// line index rather than a byte offset, so an editor can place it in its
/// own position encoding.
#[must_use]
pub fn append_spec_line_edit(content: &str, line: &str) -> (usize, String) {
    let lines = content.lines().count();
    let nl = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    if content.is_empty() || content.ends_with('\n') {
        (lines, format!("{line}{nl}"))
    } else {
        (lines - 1, format!("{nl}{line}{nl}"))
    }
}

/// The character inside `[ ]` that marks `status`.
#[must_use]
pub fn status_marker(status: SpecStatus) -> char {
    match status {
        SpecStatus::Implemented => 'x',
        SpecStatus::Open => ' ',
        SpecStatus::Deferred => 'D',
    }
}

/// Rewrite the first visible spec line that defines `spec_id` with
/// `render`, keeping every other line byte for byte and the trailing
/// newline as it was. `None` if no visible line defines `spec_id`.
fn replace_definition_line(
    content: &str,
    spec_id: &SpecId,
    render: impl FnOnce(&SpecLineMatch) -> String,
) -> Option<String> {
    let (target_idx, m) = spec_line_matches(content).find(|(_, m)| &m.id == spec_id)?;
    let bom = if target_idx == 0 && content.starts_with('\u{feff}') {
        "\u{feff}"
    } else {
        ""
    };
    let replacement = format!("{bom}{}", render(&m));
    let updated = content
        .lines()
        .enumerate()
        .map(|(idx, line)| {
            if idx == target_idx {
                replacement.as_str()
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    if content.ends_with('\n') {
        Some(updated + "\n")
    } else {
        Some(updated)
    }
}

/// Load and parse an EARS spec file.
///
/// # Errors
/// Returns [`LidError::Io`] when the file cannot be read. Problems in
/// the content are recorded on the result (see [`parse_spec_file`]).
pub fn load_spec_file(path: &Path) -> Result<SpecFile> {
    let content = fs::read_to_string(path).map_err(|source| LidError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(parse_spec_file(&content, path))
}

/// The spec a [`SPEC_LINE_RE`] match defines, or why it defines none.
/// `caps` must come from `SPEC_LINE_RE`.
fn spec_line(
    caps: &regex::Captures<'_>,
    line_no: usize,
    raw_line: &str,
) -> Result<SpecLine, MalformedSpecLine> {
    let status = match marker_of(caps).map(|m| m.as_str()) {
        Some("x") => SpecStatus::Implemented,
        Some("D") => SpecStatus::Deferred,
        Some(" ") => SpecStatus::Open,
        // Regex character class forbids any other value.
        _ => unreachable!("SPEC_LINE_RE constrains status marker to [ xD]"),
    };
    let raw_id = &caps["id"];
    let id = SpecId::parse(raw_id).map_err(|e| {
        let detail = match e {
            LidError::InvalidSpecId { reason, .. } => reason.to_owned(),
            other => other.to_string(),
        };
        MalformedSpecLine {
            line: line_no,
            text: raw_line.to_owned(),
            reason: MalformedSpecReason::InvalidId {
                id: raw_id.to_owned(),
                detail,
            },
        }
    })?;
    Ok(SpecLine {
        id,
        status,
        text: caps["text"].to_owned(),
        line: line_no,
    })
}

/// Parse an EARS spec file from an in-memory string. `source_path` is
/// recorded on the result and need not exist on disk.
///
/// Content never fails the parse: a spec-shaped line whose ID is invalid,
/// or that misses the spec-line grammar by its indent, bullet, marker, case
/// or punctuation, goes to [`SpecFile::malformed`] instead of
/// [`SpecFile::specs`].
#[must_use]
pub fn parse_spec_file(content: &str, source_path: &Path) -> SpecFile {
    let content = super::strip_bom(content);
    let mut specs: Vec<SpecLine> = Vec::new();
    let mut implementing_artifacts: Vec<PathBuf> = Vec::new();
    let mut lld: Option<PathBuf> = None;
    let mut in_artifacts_section = false;
    let mut prefix: Option<String> = None;
    let mut malformed: Vec<MalformedSpecLine> = Vec::new();
    let mut prefixes: Option<Vec<String>> = None;
    // The frontmatter's last `next:`: its line, text and value.
    let mut next: Option<(usize, String, String)> = None;

    // YAML frontmatter state: detect `---` on the very first line.
    let mut first_line = true;
    let mut in_frontmatter = false;
    let hidden = hidden_lines(content);

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;

        if first_line {
            first_line = false;
            if raw_line.trim() == "---" {
                in_frontmatter = true;
                continue;
            }
        }

        if in_frontmatter {
            if raw_line.trim() == "---" {
                in_frontmatter = false;
                // The last `next:` is the one `frontmatter_value` reads.
                if let Some((line, text, value)) = next.take()
                    && value.parse::<u64>().is_err()
                {
                    malformed.push(MalformedSpecLine {
                        line,
                        text,
                        reason: MalformedSpecReason::InvalidNext { value },
                    });
                }
            } else if let Some(val) = raw_line.strip_prefix("next:") {
                let val = val.trim();
                next = (!val.is_empty()).then(|| (line_no, raw_line.to_owned(), val.to_owned()));
            } else if let Some(val) = raw_line.strip_prefix("prefix:")
                && !val.trim().is_empty()
            {
                prefix = Some(val.trim().to_owned());
            }
            continue;
        }

        // Fenced examples and commented-out text define nothing, and do
        // not end an open `Implementing artifacts` list either.
        if hidden[idx] {
            continue;
        }
        // The frontmatter, which declares `prefix:`, is behind us.
        let prefixes: &[String] =
            prefixes.get_or_insert_with(|| file_prefixes(prefix.as_deref(), source_path));

        if let Some(caps) = SPEC_LINE_RE.captures(raw_line) {
            // Spec lines always close the `Implementing artifacts` bullet list.
            in_artifacts_section = false;
            match spec_line(&caps, line_no, raw_line) {
                Ok(spec) => specs.push(spec),
                // An invalid ID is reported only when it is meant as one:
                // `- [ ] **TODO-NEXT**: …` is a task item.
                Err(bad) if meant_as_spec_id(&caps["id"], prefixes) => malformed.push(bad),
                Err(_) => {}
            }
            continue;
        }

        // A line meant as a spec that the grammar rejects is reported, not
        // dropped, and never read as an implementing-artifact bullet.
        if let Some(reason) = classify_near_miss(raw_line, prefixes) {
            in_artifacts_section = false;
            malformed.push(MalformedSpecLine {
                line: line_no,
                text: raw_line.to_owned(),
                reason,
            });
            continue;
        }

        if let Some(caps) = LLD_HEADER_RE.captures(raw_line) {
            lld = Some(PathBuf::from(&caps[1]));
            in_artifacts_section = false;
            continue;
        }

        if IMPL_ARTIFACTS_HEADER_RE.is_match(raw_line) {
            in_artifacts_section = true;
            continue;
        }

        if in_artifacts_section {
            if let Some(caps) = BULLET_LINE_RE.captures(raw_line) {
                implementing_artifacts.extend(artifact_paths(&caps[1]).map(PathBuf::from));
                continue;
            }
            // First non-bullet, non-blank line ends the artifacts list.
            if !raw_line.trim().is_empty() {
                in_artifacts_section = false;
            }
        }
    }

    SpecFile {
        path: source_path.to_path_buf(),
        specs,
        implementing_artifacts,
        lld,
        prefix,
        malformed,
    }
}

/// Load and parse an arrow detail doc (`docs/arrows/{segment}.md`).
///
/// # Errors
/// Returns [`LidError::Io`] when the file cannot be read.
pub fn load_arrow_doc(path: &Path) -> Result<ArrowDoc> {
    let content = fs::read_to_string(path).map_err(|source| LidError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(parse_arrow_doc(&content, path))
}

/// Parse an arrow detail doc from an in-memory string.
///
/// Captures bullets under `## References` grouped by `### {Kind}`
/// subheading (`HLD`, `LLD`, `EARS`, `Tests`, `Code`), and the rows of a
/// references table (`| LLD | `docs/llds/x.md` |`), recorded as a code span. A heading that starts
/// with one of these and goes on with a description, such as
/// `### Tests / Evals`, counts as that section.
/// Bullets under any other heading are dropped and the heading is recorded
/// in `unrecognized_reference_sections`, so that future additions to the
/// methodology don't fail parsing. Bullet text is collected from all inline events (plain
/// text, inline code) so that both `` `path.md` `` and `path.md §Section`
/// forms are preserved verbatim for later path resolution. A nested
/// bullet is recorded on its own, after its parent, and its text is not
/// part of the parent's; a bullet with no path in it is ignored by every
/// reader, so a sub-bullet note costs nothing.
#[must_use]
pub fn parse_arrow_doc(content: &str, source_path: &Path) -> ArrowDoc {
    let content = super::strip_bom(content);
    let mut refs = ArrowReferences::default();
    let mut unrecognized: Vec<String> = Vec::new();
    let mut in_references = false;
    let mut section: Option<&'static str> = None;
    let mut collecting_heading: Option<HeadingLevel> = None;
    let mut heading_buf = String::new();
    // Every bullet under `## References` in document order, with its
    // section, and the bullets open around the current event, innermost
    // last: a nested bullet is its own entry and does not take its parent's
    // text.
    let mut bullets: Vec<(Option<&'static str>, String)> = Vec::new();
    let mut open: Vec<usize> = Vec::new();

    for event in Parser::new(content) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                collecting_heading = Some(level);
                heading_buf.clear();
                open.clear();
            }
            Event::End(TagEnd::Heading(level)) => {
                let text = heading_buf.trim().to_owned();
                collecting_heading = None;
                match level {
                    HeadingLevel::H2 => {
                        in_references = text == "References";
                        section = None;
                    }
                    HeadingLevel::H3 if in_references => {
                        section = reference_section(&text);
                        if section.is_none() {
                            unrecognized.push(text);
                        }
                    }
                    HeadingLevel::H3 => section = None,
                    _ => {}
                }
            }
            Event::Text(t) | Event::Code(t) if collecting_heading.is_some() => {
                heading_buf.push_str(&t);
            }
            Event::Start(Tag::Item) if in_references => {
                bullets.push((section, String::new()));
                open.push(bullets.len() - 1);
            }
            Event::End(TagEnd::Item) => {
                open.pop();
            }
            Event::Text(t) => {
                if let Some(&i) = open.last() {
                    bullets[i].1.push_str(&t);
                }
            }
            Event::Code(t) => {
                if let Some(&i) = open.last() {
                    let buf = &mut bullets[i].1;
                    buf.push('`');
                    buf.push_str(&t);
                    buf.push('`');
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some(&i) = open.last() {
                    bullets[i].1.push(' ');
                }
            }
            _ => {}
        }
    }
    for (section, bullet) in bullets {
        let bullet = bullet.trim().to_owned();
        if bullet.is_empty() {
            continue;
        }
        match section {
            Some("HLD") => refs.hld.push(bullet),
            Some("LLD") => refs.lld.push(bullet),
            Some("EARS") => refs.ears.push(bullet),
            Some("Tests") => refs.tests.push(bullet),
            Some("Code") => refs.code.push(bullet),
            _ => {}
        }
    }

    for r in table_references(content) {
        let list = match r.section.as_str() {
            "HLD" => &mut refs.hld,
            "LLD" => &mut refs.lld,
            "EARS" => &mut refs.ears,
            "Tests" => &mut refs.tests,
            _ => &mut refs.code,
        };
        // A path both listed and tabled is one reference.
        if !list
            .iter()
            .any(|b| arrow_ref_path(b) == Some(r.path.as_str()))
        {
            list.push(r.raw);
        }
    }

    ArrowDoc {
        path: source_path.to_path_buf(),
        references: refs,
        unrecognized_reference_sections: unrecognized,
    }
}

/// The section a references table row is about, from the words of its
/// first column: `HLD sections`, `High-level design`, `LLD`, `EARS specs`,
/// `Tests`, `Source`. A label naming two (`Design spec`) names none.
fn table_row_section(label: &str) -> Option<&'static str> {
    let label = label
        .to_ascii_lowercase()
        .replace("high-level design", "hld")
        .replace("high level design", "hld")
        .replace("high-level", "hld")
        .replace("high level", "hld");
    let words: Vec<&str> = label
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |keys: &[&str]| words.iter().any(|w| keys.iter().any(|k| w.starts_with(k)));
    let named: Vec<&'static str> = [
        ("HLD", &["hld"][..]),
        ("LLD", &["lld", "design"]),
        ("EARS", &["ears", "spec"]),
        ("Tests", &["test", "eval"]),
        ("Code", &["code", "source", "src"]),
    ]
    .into_iter()
    .filter(|(_, keys)| has(keys))
    .map(|(section, _)| section)
    .collect();
    match named.as_slice() {
        [one] => Some(one),
        _ => None,
    }
}

/// The paths in tables under `## References`, outside an unrecognised `###`
/// subsection: a row (the header row too) whose first column names a
/// section gives every code-span path in its other columns, except one
/// right after the word "pending", which names a file not yet written.
fn table_references(content: &str) -> Vec<ArrowRefSpan> {
    #[derive(Default)]
    struct Cell {
        /// The text since the last code span.
        text: String,
        /// Code spans: their text, the cell text just before them, and their
        /// byte range in `content` (backticks included).
        spans: Vec<(String, String, std::ops::Range<usize>)>,
        /// All the cell's text, code spans included.
        label: String,
    }
    let mut out = Vec::new();
    let mut in_references = false;
    let mut in_unknown = false;
    let mut heading: Option<String> = None;
    let mut row: Option<Vec<Cell>> = None;
    for (event, range) in Parser::new_ext(content, Options::ENABLE_TABLES).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { .. }) => heading = Some(String::new()),
            Event::End(TagEnd::Heading(level)) => {
                let text = heading.take().unwrap_or_default();
                match level {
                    HeadingLevel::H2 => {
                        in_references = text.trim() == "References";
                        in_unknown = false;
                    }
                    HeadingLevel::H3 => in_unknown = reference_section(text.trim()).is_none(),
                    _ => {}
                }
            }
            Event::Text(t) | Event::Code(t) if heading.is_some() => {
                if let Some(h) = heading.as_mut() {
                    h.push_str(&t);
                }
            }
            Event::Start(Tag::TableRow | Tag::TableHead) if in_references && !in_unknown => {
                row = Some(Vec::new());
            }
            Event::Start(Tag::TableCell) => {
                if let Some(r) = row.as_mut() {
                    r.push(Cell::default());
                }
            }
            Event::Text(t) => {
                if let Some(cell) = row.as_mut().and_then(|r| r.last_mut()) {
                    cell.text.push_str(&t);
                    cell.label.push_str(&t);
                }
            }
            Event::Code(t) => {
                if let Some(cell) = row.as_mut().and_then(|r| r.last_mut()) {
                    cell.spans
                        .push((t.to_string(), std::mem::take(&mut cell.text), range));
                    cell.label.push_str(&t);
                }
            }
            Event::End(TagEnd::TableRow | TagEnd::TableHead) => {
                let Some(cells) = row.take() else { continue };
                let Some((label, rest)) = cells.split_first() else {
                    continue;
                };
                let Some(section) = table_row_section(&label.label) else {
                    continue;
                };
                for (path, before, span) in rest.iter().flat_map(|c| &c.spans) {
                    let path = path.trim();
                    let pending = before
                        .split(|c: char| !c.is_ascii_alphanumeric())
                        .rfind(|w| !w.is_empty())
                        .is_some_and(|w| w.eq_ignore_ascii_case("pending"));
                    // A span with a space is prose in code (`GET /health`), not a path.
                    if !looks_like_path(path) || path.contains(char::is_whitespace) || pending {
                        continue;
                    }
                    let Some(at) = content[span.clone()].find(path) else {
                        continue;
                    };
                    let start = span.start + at;
                    out.push(ArrowRefSpan {
                        section: section.to_owned(),
                        raw: format!("`{path}`"),
                        path: path.to_owned(),
                        byte_range: start..start + path.len(),
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// The path in an arrow-doc reference bullet, or `None` for a prose bullet.
///
/// Bullets may be decorated: `docs/llds/auth.md`, `` `docs/llds/auth.md` ``,
/// `` `docs/llds/auth.md` § Section ``, `` `docs/llds/auth.md` — note ``.
/// Takes the first code span if there is one, otherwise the text before the
/// first `§`, dash, `;` or ` (`, and keeps it only if it looks like a path (has
/// a `/` or a known extension). Shared by the reference checks and the
/// editor's links, so both agree on what the path is.
#[must_use]
pub fn arrow_ref_path(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let candidate = if let Some(span) = extract_first_code_span(trimmed) {
        span.trim()
    } else {
        // A note after the path: `§ …`, `— …`, `; …`, or anything after
        // its first space (` (12 specs)`, ` - …`, ` see the flow`).
        let stop = ["§", "—", "–", ";"]
            .iter()
            .filter_map(|c| trimmed.find(c))
            .min()
            .unwrap_or(trimmed.len());
        trimmed[..stop]
            .split_whitespace()
            .next()
            .unwrap_or_default()
    };
    looks_like_path(candidate).then_some(candidate)
}

fn extract_first_code_span(s: &str) -> Option<&str> {
    let start = s.find('`')?;
    let after = &s[start + 1..];
    let end = after.find('`')?;
    Some(&after[..end])
}

fn looks_like_path(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    if s.contains('/') {
        return true;
    }
    matches!(
        std::path::Path::new(s).extension().and_then(|e| e.to_str()),
        Some("md" | "yaml" | "yml" | "rs" | "ts" | "tsx" | "py" | "go" | "java" | "scala")
    )
}

/// One path in an arrow doc's `## References`, with its position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrowRefSpan {
    /// The section its `###` heading names: `HLD`, `LLD`, `EARS`, `Tests`
    /// or `Code`, never the heading's own wording.
    pub section: String,
    /// The bullet as [`parse_arrow_doc`] records it.
    pub raw: String,
    /// The path, as [`arrow_ref_path`] extracts it.
    pub path: String,
    /// Byte range of the path in the content passed in.
    pub byte_range: std::ops::Range<usize>,
}

/// The path of every reference under `## References` in an arrow doc, with
/// its byte range in `content`: the same bullets [`parse_arrow_doc`]
/// records, in the `###` subsections that name a section only, then the
/// paths of a references table.
#[must_use]
pub fn arrow_reference_spans(content: &str) -> Vec<ArrowRefSpan> {
    let mut out = Vec::new();
    let mut in_references = false;
    let mut section: Option<&'static str> = None;
    let mut collecting_heading = false;
    let mut heading_buf = String::new();
    // The items open around the current event, innermost last: a nested
    // item's text is its own, not its parent's.
    let mut items: Vec<RefItem> = Vec::new();

    for (event, range) in Parser::new(content).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { .. }) => {
                collecting_heading = true;
                heading_buf.clear();
                items.clear();
            }
            Event::End(TagEnd::Heading(level)) => {
                collecting_heading = false;
                let text = heading_buf.trim().to_owned();
                match level {
                    HeadingLevel::H2 => {
                        in_references = text == "References";
                        section = None;
                    }
                    HeadingLevel::H3 if in_references => section = reference_section(&text),
                    HeadingLevel::H3 => section = None,
                    _ => {}
                }
            }
            Event::Text(t) | Event::Code(t) if collecting_heading => heading_buf.push_str(&t),
            Event::Start(Tag::Item) if in_references => items.push(RefItem::default()),
            Event::End(TagEnd::Item) => {
                let Some(it) = items.pop() else {
                    continue;
                };
                let Some(section) = section else {
                    continue;
                };
                let raw = it.buf.trim();
                let Some(path) = arrow_ref_path(raw) else {
                    continue;
                };
                let Some(byte_range) = it.locate(content, raw, path) else {
                    continue;
                };
                out.push(ArrowRefSpan {
                    section: section.to_owned(),
                    raw: raw.to_owned(),
                    path: path.to_owned(),
                    byte_range,
                });
            }
            Event::Text(t) => {
                if let Some(it) = items.last_mut() {
                    it.text.push((it.buf.len(), t.len(), range));
                    it.buf.push_str(&t);
                }
            }
            Event::Code(t) => {
                if let Some(it) = items.last_mut() {
                    it.code.get_or_insert(range);
                    it.buf.push('`');
                    it.buf.push_str(&t);
                    it.buf.push('`');
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some(it) = items.last_mut() {
                    it.buf.push(' ');
                }
            }
            _ => {}
        }
    }
    // A nested item ends before its parent: back to document order.
    out.sort_by_key(|s| s.byte_range.start);
    out.extend(table_references(content));
    out
}

/// A reference bullet being collected by [`arrow_reference_spans`].
#[derive(Debug, Default)]
struct RefItem {
    /// The bullet's text as [`parse_arrow_doc`] builds it.
    buf: String,
    /// Each text event: its offset and length in `buf`, and its source range.
    /// They differ in length when the source has an escape or an entity.
    text: Vec<(usize, usize, std::ops::Range<usize>)>,
    /// Source range of the first code span.
    code: Option<std::ops::Range<usize>>,
}

impl RefItem {
    /// Source range of `path`, which [`arrow_ref_path`] took from `raw`, a
    /// trim of `buf`.
    fn locate(&self, content: &str, raw: &str, path: &str) -> Option<std::ops::Range<usize>> {
        // `arrow_ref_path` takes the first code span when there is one, so
        // look there: searching the whole item could land on an earlier
        // plain-text copy of a code-span path.
        if let Some(code) = &self.code {
            let at = content.get(code.clone())?.find(path)?;
            return Some(code.start + at..code.start + at + path.len());
        }
        // Otherwise the path starts the bullet's text, which may have been
        // unescaped (`my\_file`, `&amp;`), so map its `buf` offsets back
        // through the text events instead of searching the source.
        let start = self.buf.len() - self.buf.trim_start().len() + raw.find(path)?;
        let end = start + path.len();
        Some(self.source_offset(start, false)?..self.source_offset(end, true)?)
    }

    /// The source offset of `buf` offset `at`: as an end bound when `end`,
    /// else as a start bound. Inside an event whose text differs from its
    /// source only its edges map.
    fn source_offset(&self, at: usize, end: bool) -> Option<usize> {
        self.text.iter().find_map(|(off, len, src)| {
            let inside = if end {
                *off < at && at <= off + len
            } else {
                *off <= at && at < off + len
            };
            if !inside {
                return None;
            }
            let delta = at - off;
            if *len == src.len() {
                Some(src.start + delta)
            } else if delta == 0 {
                Some(src.start)
            } else if delta == *len {
                Some(src.end)
            } else {
                None
            }
        })
    }
}

/// Load and parse a standalone decision document.
///
/// The `scope` must be determined by the caller from the file's location:
/// `DecisionScope::Project` for files under `docs/decisions/` and
/// `DecisionScope::Node { segment }` for files under
/// `docs/intent/<segment>/decisions/`.
///
/// # Errors
/// Returns [`LidError::Io`] when the file cannot be read.
pub fn load_decision_doc(path: &Path, scope: DecisionScope) -> Result<DecisionDoc> {
    let content = fs::read_to_string(path).map_err(|source| LidError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(parse_decision_doc(&content, path, scope))
}

/// Parse a decision document from an in-memory string.
///
/// Extracts the first H1 heading as the title. Returns an empty title when
/// no `# Heading` line is present — the `decisions-structure` check flags
/// that case as a warning.
#[must_use]
pub fn parse_decision_doc(content: &str, source_path: &Path, scope: DecisionScope) -> DecisionDoc {
    let content = super::strip_bom(content);
    let title = content
        .lines()
        .find_map(|line| line.strip_prefix("# "))
        .unwrap_or("")
        .trim()
        .to_owned();
    DecisionDoc {
        path: source_path.to_path_buf(),
        scope,
        title,
    }
}

/// Load and parse a Low-Level Design doc (`docs/llds/{name}.md`).
///
/// # Errors
/// Returns [`LidError::Io`] when the file cannot be read.
pub fn load_lld(path: &Path) -> Result<LldDoc> {
    let content = fs::read_to_string(path).map_err(|source| LidError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(parse_lld(&content, path))
}

/// Parse an LLD from an in-memory string, extracting rows of the
/// `Decisions & Alternatives` table when present.
///
/// Uses `pulldown-cmark` with GFM table support so that escaped pipes
/// inside cells (`` `key: a \| b` ``) and alignment markers are handled
/// correctly. The header row (column names) and separator row are emitted
/// as a `TableHead` event and are skipped; only `TableRow` events
/// contribute `DecisionRow` values. The methodology's canonical shape is
/// four columns (Decision, Chosen, Alternatives, Rationale); any row with
/// fewer typed cells is padded with empty strings by the parser.
///
/// Spec-shaped lines (`- [x] **ID**: …`) are collected into `spec_lines`
/// so the misplaced-EARS check can flag them; lines inside fenced code
/// blocks and HTML comments are skipped, as in specs files, and lines
/// whose ID fails validation are ignored.
#[must_use]
pub fn parse_lld(content: &str, source_path: &Path) -> LldDoc {
    let content = super::strip_bom(content);
    let mut decisions: Vec<DecisionRow> = Vec::new();
    let mut in_decisions_h2 = false;
    let mut collecting_h2 = false;
    let mut h2_buf = String::new();
    let mut in_table = false;
    let mut decisions_table = false;
    let mut is_header_row = false;
    let mut current_row: Vec<String> = Vec::new();
    let mut in_cell = false;
    let mut cell_buf = String::new();

    for event in Parser::new_ext(content, Options::ENABLE_TABLES) {
        match event {
            Event::Start(Tag::Heading {
                level: HeadingLevel::H2,
                ..
            }) => {
                collecting_h2 = true;
                h2_buf.clear();
                in_table = false;
            }
            Event::Text(t) if collecting_h2 => h2_buf.push_str(&t),
            Event::End(TagEnd::Heading(HeadingLevel::H2)) => {
                collecting_h2 = false;
                in_decisions_h2 = matches!(
                    h2_buf.trim(),
                    "Decisions & Alternatives" | "Decisions and Alternatives"
                );
            }
            Event::Start(Tag::Table(_)) if in_decisions_h2 => {
                in_table = true;
                decisions_table = true;
            }
            Event::End(TagEnd::Table) => in_table = false,
            Event::Start(Tag::TableHead) => is_header_row = true,
            Event::End(TagEnd::TableHead) => is_header_row = false,
            Event::Start(Tag::TableRow) => current_row.clear(),
            Event::End(TagEnd::TableRow) if in_table && !is_header_row => {
                let inferred = current_row.iter().any(|c| c.contains("[inferred]"));
                decisions.push(DecisionRow {
                    decision: current_row.first().cloned().unwrap_or_default(),
                    chosen: current_row.get(1).cloned().unwrap_or_default(),
                    alternatives: current_row.get(2).cloned().unwrap_or_default(),
                    rationale: current_row.get(3).cloned().unwrap_or_default(),
                    inferred,
                });
                current_row.clear();
            }
            Event::Start(Tag::TableCell) if in_table => {
                in_cell = true;
                cell_buf.clear();
            }
            Event::End(TagEnd::TableCell) if in_table && !is_header_row => {
                current_row.push(std::mem::take(&mut cell_buf).trim().to_owned());
                in_cell = false;
            }
            Event::End(TagEnd::TableCell) if in_table => in_cell = false,
            Event::Text(t) | Event::Code(t) if in_cell && !is_header_row => {
                cell_buf.push_str(&t);
            }
            _ => {}
        }
    }

    let spec_lines = spec_line_matches(content)
        .map(|(idx, m)| SpecLine {
            id: m.id,
            status: m.status,
            text: m.text,
            line: idx + 1,
        })
        .collect();

    LldDoc {
        path: source_path.to_path_buf(),
        prefix: frontmatter_prefix(content),
        decisions_table,
        decisions,
        spec_lines,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_reference_bullet_keeps_its_path_when_it_has_sub_bullets() {
        let doc = "## References\n\n### LLD\n- docs/a.md\n  - sub note\n- Design docs:\n  - `docs/b.md`\n";
        let refs = parse_arrow_doc(doc, Path::new("a.md")).references;
        assert_eq!(
            refs.lld,
            vec!["docs/a.md", "sub note", "Design docs:", "`docs/b.md`"]
        );
        let paths: Vec<String> = arrow_reference_spans(doc)
            .into_iter()
            .map(|s| {
                assert_eq!(doc[s.byte_range.clone()], s.path);
                s.path
            })
            .collect();
        assert_eq!(paths, vec!["docs/a.md", "docs/b.md"]);
    }

    #[test]
    fn arrow_reference_spans_locate_the_path() {
        let doc = "# Arrow: auth\n\n- docs/not-a-ref.md\n\n## References\n\n### LLD\n- docs/intent/auth/auth-design.md\n- `docs/llds/x.md` § Tokens\n\n### EARS\n- docs/intent/auth/auth-specs.md — the specs\n- prose only\n\n### Other\n- docs/other.md\n\n## Notes\n- docs/notes.md\n";
        let got: Vec<(String, String, &str)> = arrow_reference_spans(doc)
            .into_iter()
            .map(|s| {
                assert_eq!(&doc[s.byte_range.clone()], s.path);
                (s.section, s.path.clone(), &doc[s.byte_range])
            })
            .collect();
        let paths: Vec<(&str, &str)> = got
            .iter()
            .map(|(sec, p, _)| (sec.as_str(), p.as_str()))
            .collect();
        assert_eq!(
            paths,
            vec![
                ("LLD", "docs/intent/auth/auth-design.md"),
                ("LLD", "docs/llds/x.md"),
                ("EARS", "docs/intent/auth/auth-specs.md"),
            ]
        );
    }

    #[test]
    fn arrow_reference_span_points_at_the_code_span() {
        let doc = "## References\n\n### LLD\n- docs/README.md, see `README.md`\n";
        let spans = arrow_reference_spans(doc);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].path, "README.md");
        let line_start = doc.find("- docs").unwrap();
        // Inside the backticks, not the tail of `docs/README.md` at 7.
        assert_eq!(spans[0].byte_range.start - line_start, 23);
        assert_eq!(&doc[spans[0].byte_range.clone()], "README.md");
    }

    #[test]
    fn arrow_reference_span_survives_markdown_escapes() {
        let doc = "## References\n\n### LLD\n- docs/my\\_file.md\n- docs/a&amp;b.md\n";
        let spans = arrow_reference_spans(doc);
        let got: Vec<(&str, &str)> = spans
            .iter()
            .map(|s| (s.path.as_str(), &doc[s.byte_range.clone()]))
            .collect();
        assert_eq!(
            got,
            vec![
                ("docs/my_file.md", "docs/my\\_file.md"),
                ("docs/a&b.md", "docs/a&amp;b.md"),
            ]
        );
    }

    #[test]
    fn arrow_ref_path_extracts_decorated_bullets() {
        assert_eq!(arrow_ref_path("docs/a.md"), Some("docs/a.md"));
        assert_eq!(arrow_ref_path("`docs/a.md` § S"), Some("docs/a.md"));
        assert_eq!(arrow_ref_path("docs/a.md — note"), Some("docs/a.md"));
        assert_eq!(arrow_ref_path("`a.md` (12 specs)"), Some("a.md"));
        assert_eq!(arrow_ref_path("just prose"), None);
        // A note after a bare path, as real arrow docs write them.
        assert_eq!(
            arrow_ref_path("docs/high-level-design.md (System Design)"),
            Some("docs/high-level-design.md")
        );
        assert_eq!(
            arrow_ref_path("docs/specs/chat-specs.md (39 specs: 35 active)"),
            Some("docs/specs/chat-specs.md")
        );
        assert_eq!(
            arrow_ref_path("docs/llds/chat.md - created 2026-03-14"),
            Some("docs/llds/chat.md")
        );
        assert_eq!(arrow_ref_path("docs/x.md see the flow"), Some("docs/x.md"));
        assert_eq!(arrow_ref_path("docs/x.md–note"), Some("docs/x.md"));
    }

    #[test]
    fn task_list_lines_without_a_spec_id_are_not_near_misses() {
        for line in [
            "- [x] TODO: tidy up",
            "- [ ] Phase-1: plan",
            "- AUTH-001: no marker",
        ] {
            assert!(near_miss(line).is_empty(), "{line}");
        }
    }

    #[test]
    fn frontmatter_prefix_reads_the_leading_block_only() {
        assert_eq!(
            frontmatter_prefix("---\nprefix: AUTH\n---\n# x\n").as_deref(),
            Some("AUTH")
        );
        assert_eq!(
            frontmatter_prefix("\u{feff}---\nprefix:  BILL \n---\n").as_deref(),
            Some("BILL")
        );
        assert_eq!(frontmatter_prefix("# x\nprefix: AUTH\n"), None);
        assert_eq!(
            frontmatter_prefix("---\ntitle: t\n---\nprefix: AUTH\n"),
            None
        );
        assert_eq!(frontmatter_prefix("---\nprefix:\n---\n"), None);
        assert_eq!(frontmatter_prefix(""), None);
        assert_eq!(
            frontmatter_prefix("---\r\nprefix: AUTH\r\n---\r\n").as_deref(),
            Some("AUTH")
        );
        // A repeated key: the last one wins, as in `parse_spec_file`.
        assert_eq!(
            frontmatter_prefix("---\nprefix: A\nprefix: B\n---\n").as_deref(),
            Some("B")
        );
    }

    fn parse(content: &str) -> SpecFile {
        parse_spec_file(content, Path::new("<inline>.md"))
    }

    fn parse_in(content: &str, path: &str) -> SpecFile {
        parse_spec_file(content, Path::new(path))
    }

    /// Mirrors the upstream `docs/specs/arrow-maintenance-specs.md` header
    /// + body shape.
    const UPSTREAM_SHAPED: &str = "\
# arrow-maintenance command-mode specs

**LLD**: docs/llds/arrow-maintenance.md
**Implementing artifacts**:
- plugins/arrow-maintenance/skills/arrow-maintenance/SKILL.md
- plugins/arrow-maintenance/skills/arrow-maintenance/references/index-schema.md

**Scope**: These specs cover the command-mode behavior.

Status markers: `[x]` implemented · `[ ]` active gap · `[D]` deferred

---

## Invocation Dispatch

- [x] **ARROW-MAINT-001**: When the user invokes `/arrow-maintenance`, the system SHALL run an audit-and-update pass.
- [ ] **ARROW-MAINT-002**: Future behavior not yet implemented.
- [D] **ARROW-MAINT-003**: Deferred for a later milestone.
";

    #[test]
    fn parses_status_markers() {
        let f = parse(UPSTREAM_SHAPED);
        assert_eq!(f.specs.len(), 3);
        assert_eq!(f.specs[0].status, SpecStatus::Implemented);
        assert_eq!(f.specs[1].status, SpecStatus::Open);
        assert_eq!(f.specs[2].status, SpecStatus::Deferred);
    }

    #[test]
    fn captures_ids_and_text() {
        let f = parse(UPSTREAM_SHAPED);
        assert_eq!(f.specs[0].id.as_str(), "ARROW-MAINT-001");
        assert!(f.specs[0].text.starts_with("When the user invokes"));
    }

    #[test]
    fn captures_line_numbers() {
        let f = parse(UPSTREAM_SHAPED);
        // The first spec is at line 16 (1-indexed); the marker block lives above.
        assert_eq!(f.specs[0].line, 16);
        assert_eq!(f.specs[1].line, 17);
        assert_eq!(f.specs[2].line, 18);
    }

    #[test]
    fn extracts_lld_header() {
        let f = parse(UPSTREAM_SHAPED);
        assert_eq!(
            f.lld.as_deref(),
            Some(Path::new("docs/llds/arrow-maintenance.md"))
        );
    }

    #[test]
    fn extracts_implementing_artifacts() {
        let f = parse(UPSTREAM_SHAPED);
        assert_eq!(f.implementing_artifacts.len(), 2);
        assert_eq!(
            f.implementing_artifacts[0],
            PathBuf::from("plugins/arrow-maintenance/skills/arrow-maintenance/SKILL.md")
        );
    }

    #[test]
    fn labelled_artifact_bullets_list_each_code_span() {
        let content = "# s\n\n**Implementing artifacts**:\n- API: `src/api.ts`\n- UI: `src/a.tsx`, `src/b.tsx` (landing)\n- Data: `clubs.members.*` and `@spec S-002`\n- src/plain.rs\n\n- [x] **S-001**: The system shall x.\n";
        let f = parse_spec_file(content, std::path::Path::new("s-specs.md"));
        let got: Vec<String> = f
            .implementing_artifacts
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        assert_eq!(
            got,
            ["src/api.ts", "src/a.tsx", "src/b.tsx", "src/plain.rs"]
        );
    }

    #[test]
    fn empty_file_returns_empty_spec_file() {
        let f = parse("");
        assert!(f.specs.is_empty(), "{:?}", f.specs);
        assert!(
            f.implementing_artifacts.is_empty(),
            "{:?}",
            f.implementing_artifacts
        );
        assert!(f.lld.is_none());
    }

    #[test]
    fn file_with_no_lld_or_artifacts_still_parses() {
        let content = "\
# Just specs

- [x] **AUTH-001**: text.
- [ ] **AUTH-002**: more text.
";
        let f = parse(content);
        assert_eq!(f.specs.len(), 2);
        assert!(f.lld.is_none());
        assert!(
            f.implementing_artifacts.is_empty(),
            "{:?}",
            f.implementing_artifacts
        );
    }

    #[test]
    fn spec_section_breaks_artifact_capture() {
        // Verifies that a spec line after the artifact list correctly
        // closes the in-artifacts state (no spurious paths captured).
        let content = "\
**Implementing artifacts**:
- a.md
- b.md

## Body

- [x] **AUTH-001**: text.
";
        let f = parse(content);
        assert_eq!(f.implementing_artifacts.len(), 2);
        assert_eq!(f.specs.len(), 1);
    }

    #[test]
    fn artifact_capture_ends_on_non_bullet_line() {
        let content = "\
**Implementing artifacts**:
- a.md
some prose
- not-an-artifact.md
";
        let f = parse(content);
        assert_eq!(f.implementing_artifacts.len(), 1);
        assert_eq!(f.implementing_artifacts[0], PathBuf::from("a.md"));
    }

    #[test]
    fn malformed_spec_id_is_recorded_not_fatal() {
        // `A-Z` matches the shape regex but fails the digit post-check.
        let content = "\
- [x] **AUTH-001**: before.

- [x] **A-Z**: invalid because no digit.
- [ ] **AUTH-002**: after.
";
        // `A-Z` is meant as an ID because the file's prefix is `A`.
        let f = parse_in(content, "/r/docs/intent/a/a-specs.md");
        let ids: Vec<(&str, usize)> = f.specs.iter().map(|s| (s.id.as_str(), s.line)).collect();
        assert_eq!(ids, vec![("AUTH-001", 1), ("AUTH-002", 4)]);
        assert_eq!(
            f.malformed,
            vec![MalformedSpecLine {
                line: 3,
                text: "- [x] **A-Z**: invalid because no digit.".into(),
                reason: MalformedSpecReason::InvalidId {
                    id: "A-Z".into(),
                    detail: "must contain at least one digit".into(),
                },
            }]
        );
    }

    // @spec CORE-036
    #[test]
    fn a_next_that_is_not_a_whole_number_is_malformed_at_its_line() {
        let f = parse("---\nnext: 7\nnext: 43 # keep\nprefix: A\n---\n- [x] **A-001**: x\n");
        assert_eq!(
            f.malformed,
            vec![MalformedSpecLine {
                line: 3,
                text: "next: 43 # keep".into(),
                reason: MalformedSpecReason::InvalidNext {
                    value: "43 # keep".into()
                },
            }]
        );
        assert_eq!(f.specs.len(), 1);
        for fine in ["---\nnext: 43\n---\n", "---\nnext:\n---\n", "next: x\n"] {
            assert_eq!(parse(fine).malformed, vec![], "{fine}");
        }
    }

    #[test]
    fn malformed_spec_line_ends_the_implementing_artifacts_list() {
        let content = "\
**Implementing artifacts**:
- src/a.rs
- [ ] **CORE-ABC**: bad id
- src/b.rs
";
        let f = parse_in(content, "docs/intent/core/core-specs.md");
        assert_eq!(f.implementing_artifacts, vec![PathBuf::from("src/a.rs")]);
        assert_eq!(f.malformed.len(), 1);
        assert_eq!(f.malformed[0].line, 3);
    }

    fn near_miss(line: &str) -> Vec<(usize, MalformedSpecReason)> {
        let f = parse(&format!("- [x] **CORE-001**: well formed.\n{line}\n"));
        assert_eq!(
            f.specs.len(),
            1,
            "the near miss must not load: {:?}",
            f.specs
        );
        f.malformed
            .into_iter()
            .map(|m| (m.line, m.reason))
            .collect()
    }

    #[test]
    fn near_miss_spec_lines_are_recorded_with_their_reason() {
        use MalformedSpecReason as R;
        let cases: Vec<(&str, R)> = vec![
            ("  - [x] **CORE-040**: indented", R::Indented),
            ("\t- [x] **CORE-040**: tab-indented", R::Indented),
            (
                "* [x] **CORE-040**: star bullet",
                R::WrongBullet { bullet: '*' },
            ),
            (
                "+ [x] **CORE-040**: plus bullet",
                R::WrongBullet { bullet: '+' },
            ),
            ("-[x] **CORE-040**: no space", R::NoSpaceAfterBullet),
            (
                "- [X] **CORE-040**: capital X",
                R::BadMarker { marker: "X".into() },
            ),
            (
                "- [~] **CORE-040**: tilde",
                R::BadMarker { marker: "~".into() },
            ),
            (
                "- [] **CORE-040**: empty marker",
                R::BadMarker {
                    marker: String::new(),
                },
            ),
            (
                "- [x] **core-040**: lower-case",
                R::LowercaseId {
                    id: "core-040".into(),
                },
            ),
            ("- [x] **CORE-040:** colon inside", R::ColonInsideBold),
            (
                "- [x] **CORE-040** *(eval)*: marker first",
                R::NoColonAfterId,
            ),
            ("- [x]  **CORE-040**: two spaces", R::NotCanonical),
            ("- [x] **CORE-040** : space before colon", R::NoColonAfterId),
            ("- [x] **CORE-040**:", R::NotCanonical),
            ("- [x] **CORE-040**:no space after colon", R::NotCanonical),
            ("- [x] **CORE-040** no colon at all", R::NoColonAfterId),
            (
                "- [x] **CORE-040** see https://example.com",
                R::NoColonAfterId,
            ),
            ("- [x] ** CORE-040 **: spaces inside bold", R::NotCanonical),
            (
                "- [x] AUTH-001: The system shall log in.",
                R::IdNotBold {
                    id: "AUTH-001".into(),
                },
            ),
            (
                "- `[X]` **CORE-040**: backtick capital X",
                R::BadMarker { marker: "X".into() },
            ),
            (
                "- `[x]` **core-040**: backtick lower-case",
                R::LowercaseId {
                    id: "core-040".into(),
                },
            ),
        ];
        for (line, reason) in cases {
            assert_eq!(near_miss(line), vec![(2, reason)], "{line}");
        }
    }

    #[test]
    fn backtick_spec_lines_load_and_rewrites_keep_the_form() {
        let line = "- `[x]` **AUTH-001**: a.";
        let m = find_spec_line_match(line).unwrap();
        assert_eq!(m.marker_byte_range, 4..5);
        assert!(m.backticks);
        assert_eq!(m.status, SpecStatus::Implemented);
        let id = SpecId::parse("AUTH-001").unwrap();
        let text = format!("# s\n\n{line}\n");
        assert_eq!(
            update_spec_status_in_text(&text, &id, SpecStatus::Open).unwrap(),
            "# s\n\n- `[ ]` **AUTH-001**: a.\n"
        );
        assert_eq!(
            update_spec_text_in_text(&text, &id, "b.").unwrap(),
            "# s\n\n- `[x]` **AUTH-001**: b.\n"
        );
        let f = parse(&text);
        assert_eq!(f.specs.len(), 1);
        assert_eq!(f.specs[0].id, id);
        assert_eq!(f.specs[0].status, SpecStatus::Implemented);
        assert_eq!(f.malformed.len(), 0);
    }

    #[test]
    fn the_first_applicable_reason_wins() {
        use MalformedSpecReason as R;
        assert_eq!(
            near_miss("  * [X] **core-040:** all wrong"),
            vec![(2, R::Indented)]
        );
        assert_eq!(
            near_miss("*[X] **core-040**: x"),
            vec![(2, R::WrongBullet { bullet: '*' })]
        );
        assert_eq!(
            near_miss("-[X] **core-040**: x"),
            vec![(2, R::NoSpaceAfterBullet)]
        );
        assert_eq!(
            near_miss("- [X] **core-040**: x"),
            vec![(2, R::BadMarker { marker: "X".into() })]
        );
        assert_eq!(
            near_miss("- [x] **core-040:** x"),
            vec![(
                2,
                R::LowercaseId {
                    id: "core-040".into()
                }
            )]
        );
        assert_eq!(
            near_miss("- [x] **CORE-040:** *(e)*: x"),
            vec![(2, R::ColonInsideBold)]
        );
        assert_eq!(
            near_miss("- [x] **CORE-040**  :x"),
            vec![(2, R::NoColonAfterId)]
        );
    }

    // An unbolded upper-case label with a digit is read as a meant spec ID
    // even when it is an ordinary acronym: the rule is "never dropped
    // silently", and the author rewords the line instead (#213).
    #[test]
    fn unbolded_upper_case_labels_with_a_digit_are_reported() {
        use MalformedSpecReason as R;
        assert_eq!(
            near_miss("- [ ] UTF-8: check encoding"),
            vec![(2, R::IdNotBold { id: "UTF-8".into() })]
        );
        assert_eq!(
            near_miss("- [x] ISO-8601: dates"),
            vec![(
                2,
                R::IdNotBold {
                    id: "ISO-8601".into()
                }
            )]
        );
        assert_eq!(
            near_miss("- [D] SHA-256: hashes"),
            vec![(
                2,
                R::IdNotBold {
                    id: "SHA-256".into()
                }
            )]
        );
    }

    #[test]
    fn reworded_task_items_are_ordinary_text() {
        for line in ["- [ ] Check UTF-8: encoding", "- [ ] UTF-8 check"] {
            assert_eq!(near_miss(line), vec![], "{line}");
        }
    }

    #[test]
    fn near_miss_keeps_the_raw_text() {
        let f = parse("  - [x] **CORE-040**: indented\n");
        assert_eq!(f.malformed[0].text, "  - [x] **CORE-040**: indented");
    }

    #[test]
    fn task_items_and_prose_are_not_near_misses() {
        let content = "\
- [ ] **Note**: an ordinary task item.
- [ ] **Follow-up**: hyphenated label without a digit.
- [x] **Read-only** mode is fine.
- [ ] **Phase-1**: a numbered task label.
- [x] **Step-2** done.
- [ ] **Core-040**: mixed case reads as a label.
- [x] plain task
* a plain bullet
  - nested bullet
**CORE-001** is mentioned in prose.
- see **CORE-001**: no checkbox.
| - [x] **CORE-001**: inside a table |
";
        let f = parse(content);
        assert_eq!(f.malformed, vec![]);
        assert_eq!(f.specs, vec![]);
    }

    #[test]
    fn near_miss_inside_implementing_artifacts_is_malformed_not_an_artifact() {
        let content = "\
**Implementing artifacts**:
- src/a.rs
- [X] **CORE-040**: capital X
- src/b.rs
";
        let f = parse(content);
        assert_eq!(f.implementing_artifacts, vec![PathBuf::from("src/a.rs")]);
        assert_eq!(
            f.malformed
                .iter()
                .map(|m| (m.line, m.reason.clone()))
                .collect::<Vec<_>>(),
            vec![(3, MalformedSpecReason::BadMarker { marker: "X".into() })]
        );
    }

    #[test]
    fn near_misses_in_frontmatter_fences_and_comments_are_ignored() {
        let content = "\
---
prefix: CORE
  - [x] **CORE-040**: in frontmatter
---
```
* [x] **CORE-041**: fenced example
```
<!--
- [X] **CORE-042**: commented out
-->
-[x] **CORE-043**: reported
";
        let lines: Vec<usize> = parse(content).malformed.iter().map(|m| m.line).collect();
        assert_eq!(lines, vec![11]);
    }

    #[test]
    fn malformed_lines_in_fences_are_not_recorded_and_others_keep_source_order() {
        let content = "\
- [ ] **A-A**: first
```
- [ ] **A-B**: fenced example
```
- [ ] **A-C**: second
";
        let lines: Vec<usize> = parse_in(content, "docs/intent/a/a-specs.md")
            .malformed
            .iter()
            .map(|m| m.line)
            .collect();
        assert_eq!(lines, vec![1, 5]);
    }

    /// project-layout.md §Spec lines: a label is meant as a spec ID only
    /// when it ends in an all-digit segment or starts with the file's prefix.
    // @spec CORE-035
    #[test]
    fn labels_need_a_numeric_tail_or_the_file_prefix_to_be_meant_as_ids() {
        use MalformedSpecReason as R;
        let content = "\
- [ ] **e2e-tests**: run the suite.
- [ ] **h2-upgrade**: switch protocols.
- [ ] **TODO-NEXT**: pick the next task.
- [x] **CORE-ABC**: typo'd ID.
- [x] **core-abc**: lower-case typo.
* [x] **CORE-ABC**: star bullet.
- [x] **utf-8**: numeric tail.
- [x] TODO-NEXT: no bold, no digit.
";
        let reasons: Vec<(usize, R)> = parse_in(content, "/r/docs/intent/core/core-specs.md")
            .malformed
            .into_iter()
            .map(|m| (m.line, m.reason))
            .collect();
        assert_eq!(
            reasons,
            vec![
                (
                    4,
                    R::InvalidId {
                        id: "CORE-ABC".into(),
                        detail: "must contain at least one digit".into(),
                    }
                ),
                (
                    5,
                    R::LowercaseId {
                        id: "core-abc".into()
                    }
                ),
                (6, R::WrongBullet { bullet: '*' }),
                (7, R::LowercaseId { id: "utf-8".into() }),
            ]
        );
        // The same task label is meant as an ID in a file whose prefix it
        // starts with, from the folder or from `prefix:`.
        let label = "- [ ] **e2e-tests**: run the suite.\n";
        assert_eq!(
            parse_in(label, "docs/intent/e2e/e2e-specs.md")
                .malformed
                .len(),
            1
        );
        let declared = format!("---\nprefix: E2E\n---\n{label}");
        assert_eq!(parse_in(&declared, "x-specs.md").malformed.len(), 1);
        assert_eq!(parse_in(label, "x-specs.md").malformed, vec![]);
    }

    #[test]
    fn well_formed_files_have_no_malformed_lines() {
        let f = parse("- [x] **AUTH-001**: fine.\n");
        assert_eq!(f.malformed, vec![]);
    }

    #[test]
    fn ignores_non_spec_bullets() {
        let content = "\
- Just a regular bullet, not a spec.
- [x] Also not a spec (no bold id).
- [x] **DONE**: still not a spec (id lacks a hyphen).
";
        let f = parse(content);
        assert!(f.specs.is_empty(), "{:?}", f.specs);
    }

    #[test]
    fn find_spec_line_match_extracts_id_with_byte_range() {
        let line = "- [x] **AUTH-001**: requirement text";
        let m = find_spec_line_match(line).unwrap();
        assert_eq!(m.id.as_str(), "AUTH-001");
        assert_eq!(m.status, SpecStatus::Implemented);
        assert_eq!(m.text, "requirement text");
        assert_eq!(&line[m.id_byte_range.clone()], "AUTH-001");
    }

    #[test]
    fn marker_byte_range_covers_the_status_character() {
        for (line, marker) in [
            ("- [ ] **AUTH-001**: a", " "),
            ("- [x] **AUTH-001**: a — é", "x"),
            ("- [D] **AUTH-001**: a", "D"),
        ] {
            let m = find_spec_line_match(line).unwrap();
            assert_eq!(m.marker_byte_range, 3..4);
            assert_eq!(&line[m.marker_byte_range], marker);
        }
    }

    #[test]
    fn render_spec_line_round_trips() {
        let id = SpecId::parse("AUTH-UI-007").unwrap();
        for status in [
            SpecStatus::Open,
            SpecStatus::Implemented,
            SpecStatus::Deferred,
        ] {
            let line = render_spec_line(&id, status, "The system shall — log in");
            let m = find_spec_line_match(&line).unwrap();
            assert_eq!(
                (m.id, m.status, m.text.as_str()),
                (id.clone(), status, "The system shall — log in")
            );
        }
        assert_eq!(
            render_spec_line(&id, SpecStatus::Open, "t"),
            "- [ ] **AUTH-UI-007**: t"
        );
    }

    #[test]
    fn append_spec_line_edit_inserts_at_the_end_of_the_right_line() {
        assert_eq!(
            append_spec_line_edit("# a\n\n- [ ] **A-1**: x\n", "L"),
            (3, "L\n".to_owned())
        );
        assert_eq!(
            append_spec_line_edit("# a\n- [ ] **A-1**: x", "L"),
            (1, "\nL\n".to_owned())
        );
        assert_eq!(append_spec_line_edit("", "L"), (0, "L\n".to_owned()));
    }

    #[test]
    fn append_spec_line_edit_keeps_crlf_line_endings() {
        assert_eq!(
            append_spec_line_edit("# a\r\n", "L"),
            (1, "L\r\n".to_owned())
        );
        assert_eq!(
            append_spec_line_edit("# a\r\n- [ ] **A-1**: x", "L"),
            (1, "\r\nL\r\n".to_owned())
        );
    }

    #[test]
    fn find_spec_line_match_handles_open_and_deferred_markers() {
        let open = find_spec_line_match("- [ ] **AUTH-002**: text").unwrap();
        assert_eq!(open.status, SpecStatus::Open);
        let deferred = find_spec_line_match("- [D] **AUTH-003**: text").unwrap();
        assert_eq!(deferred.status, SpecStatus::Deferred);
    }

    #[test]
    fn find_spec_line_match_returns_none_for_non_spec_lines() {
        assert!(find_spec_line_match("just prose").is_none());
        assert!(find_spec_line_match("- a regular bullet").is_none());
        assert!(find_spec_line_match("- [x] not a spec id").is_none());
    }

    #[test]
    fn handles_real_upstream_specs_file() {
        // Smoke test: parse the actual arrow-maintenance specs from the
        // upstream LID repo (vendored only as a small inline snippet).
        let content = "\
**LLD**: docs/llds/arrow-maintenance.md
**Implementing artifacts**:
- plugins/arrow-maintenance/skills/arrow-maintenance/SKILL.md

- [x] **ARROW-MAINT-001**: When the user invokes `/arrow-maintenance` on a project where `docs/arrows/` is present, the system SHALL run an audit-and-update pass.
- [x] **ARROW-MAINT-018**: When an audit detects a candidate split or merge, the system SHALL surface the candidate as a finding.
";
        let f = parse(content);
        assert_eq!(f.specs.len(), 2);
        assert_eq!(f.specs[0].id.as_str(), "ARROW-MAINT-001");
        assert_eq!(f.specs[1].id.as_str(), "ARROW-MAINT-018");
        assert_eq!(f.implementing_artifacts.len(), 1);
        assert!(f.lld.is_some());
    }

    // ── Arrow doc parser ───────────────────────────────────────────────

    fn arrow(content: &str) -> ArrowDoc {
        parse_arrow_doc(content, Path::new("<inline>.md"))
    }

    const ARROW_DOC_SAMPLE: &str = "\
# Arrow: auth

## Status

**OK** — last audited 2026-04-01.

## References

### HLD

- docs/high-level-design.md §Authentication

### LLD

- docs/llds/auth.md

### EARS

- docs/specs/auth-specs.md

### Tests

- tests/auth/login.test.ts
- tests/auth/logout.test.ts

### Code

- src/auth/login.ts
- src/auth/logout.ts

## Spec Coverage

| Category | Spec IDs | Implemented |
| --- | --- | --- |
| auth | AUTH-001 to AUTH-010 | 10 |

## Key Findings

1. Coverage is complete.
";

    #[test]
    fn arrow_doc_collects_all_reference_categories() {
        let d = arrow(ARROW_DOC_SAMPLE);
        assert_eq!(d.references.hld.len(), 1);
        assert_eq!(d.references.lld, vec!["docs/llds/auth.md".to_owned()]);
        assert_eq!(
            d.references.ears,
            vec!["docs/specs/auth-specs.md".to_owned()]
        );
        assert_eq!(d.references.tests.len(), 2);
        assert_eq!(d.references.code.len(), 2);
    }

    #[test]
    fn arrow_doc_preserves_hld_section_anchor() {
        let d = arrow(ARROW_DOC_SAMPLE);
        assert_eq!(
            d.references.hld[0],
            "docs/high-level-design.md §Authentication"
        );
    }

    #[test]
    fn arrow_doc_with_empty_content_yields_empty_references() {
        let d = arrow("");
        assert!(d.references.hld.is_empty(), "{:?}", d.references.hld);
        assert!(d.references.lld.is_empty(), "{:?}", d.references.lld);
    }

    #[test]
    fn arrow_doc_ignores_bullets_outside_references_section() {
        let content = "\
## Status
- this is not a reference

## References

### LLD
- docs/llds/auth.md

## Spec Coverage
- also not a reference
";
        let d = arrow(content);
        assert_eq!(d.references.lld, vec!["docs/llds/auth.md".to_owned()]);
        assert!(d.references.hld.is_empty(), "{:?}", d.references.hld);
        assert!(d.references.tests.is_empty(), "{:?}", d.references.tests);
    }

    #[test]
    fn arrow_doc_ignores_unknown_subsections() {
        let content = "\
## References

### Future-category

- docs/something.md

### LLD

- docs/llds/auth.md
";
        let d = arrow(content);
        assert_eq!(d.references.lld.len(), 1);
        // Unknown subsection's bullets are silently dropped.
        assert!(d.references.hld.is_empty(), "{:?}", d.references.hld);
    }

    #[test]
    fn arrow_doc_reads_headings_with_a_description_as_their_section() {
        let content = "\
## References

### Tests / Evals

- evals/core.json

### Code (site sources)

- site/index.html
";
        let d = arrow(content);
        assert_eq!(d.references.tests, vec!["evals/core.json".to_owned()]);
        assert_eq!(d.references.code, vec!["site/index.html".to_owned()]);
        assert_eq!(d.unrecognized_reference_sections, Vec::<String>::new());
    }

    #[test]
    fn arrow_doc_appends_a_variant_section_to_the_exact_one() {
        let content = "\
## References

### Tests
- tests/a.rs

### Tests / Evals
- evals/b.json
";
        let d = arrow(content);
        assert_eq!(
            d.references.tests,
            vec!["tests/a.rs".to_owned(), "evals/b.json".to_owned()]
        );
    }

    #[test]
    fn arrow_doc_drops_ambiguous_and_unknown_headings_and_records_them() {
        let content = "\
## References

### Tests / Code
- src/both.rs

### Parent
- docs/parent.md

### tests
- tests/lower.rs
";
        let d = arrow(content);
        assert_eq!(d.references, ArrowReferences::default());
        assert_eq!(
            d.unrecognized_reference_sections,
            vec![
                "Tests / Code".to_owned(),
                "Parent".to_owned(),
                "tests".to_owned()
            ]
        );
    }

    #[test]
    fn a_references_table_maps_rows_to_sections() {
        let content = "# Arrow: http\n\n## References\n\n| Artifact | Location |\n|---|---|\n| HLD sections | `docs/high-level-design.md` |\n| LLD | `docs/llds/http-server.md` |\n| EARS specs | (none yet — pending `docs/specs/http-server.md`) |\n| Source | `src/server.rs`, `src/routes.rs` |\n| Tests | (none yet) |\n| Notes | `docs/notes.md` |\n";
        let d = parse_arrow_doc(content, Path::new("docs/arrows/http.md"));
        assert_eq!(d.references.hld, ["`docs/high-level-design.md`"]);
        assert_eq!(d.references.lld, ["`docs/llds/http-server.md`"]);
        assert!(d.references.ears.is_empty(), "pending is not yet a file");
        assert_eq!(d.references.code, ["`src/server.rs`", "`src/routes.rs`"]);
        assert_eq!(d.references.tests.len(), 0);
        assert_eq!(d.unrecognized_reference_sections.len(), 0);
        let spans = arrow_reference_spans(content);
        let got: Vec<(&str, &str)> = spans
            .iter()
            .map(|s| (s.section.as_str(), &content[s.byte_range.clone()]))
            .collect();
        assert_eq!(
            got,
            [
                ("HLD", "docs/high-level-design.md"),
                ("LLD", "docs/llds/http-server.md"),
                ("Code", "src/server.rs"),
                ("Code", "src/routes.rs"),
            ]
        );
    }

    #[test]
    fn bullets_and_a_table_can_both_list_references() {
        let content = "## References\n\n### EARS\n- docs/specs/a.md\n\n| LLD | `docs/llds/a.md` |\n|---|---|\n| Evals | `evals/a.json` |\n| EARS | `docs/specs/a.md` |\n\n### Other\n\n| Code | `src/other.rs` |\n|---|---|\n\n## Notes\n\n| What | Where |\n|---|---|\n| LLD | `docs/llds/ignored.md` |\n";
        let d = parse_arrow_doc(content, Path::new("docs/arrows/a.md"));
        assert_eq!(
            d.references.ears,
            ["docs/specs/a.md"],
            "listed and tabled is one reference"
        );
        assert_eq!(
            d.references.lld,
            ["`docs/llds/a.md`"],
            "the header row counts; Notes does not"
        );
        assert_eq!(d.references.tests, ["`evals/a.json`"]);
        assert!(
            d.references.code.is_empty(),
            "a table under an unrecognised ### is not read"
        );

        // Several paths in a cell, a path in a third column, and "pending"
        // only for the path right after it.
        let content = "## References\n\n| Artifact | Where | Also |\n|---|---|---|\n| Specs | `docs/specs/a.md` (pending `docs/specs/b.md`), `docs/specs/c.md` | `docs/specs/d.md` |\n| Code depending on | `src/pending/x.rs` |\n";
        let d = parse_arrow_doc(content, Path::new("docs/arrows/a.md"));
        assert_eq!(
            d.references.ears,
            [
                "`docs/specs/a.md`",
                "`docs/specs/c.md`",
                "`docs/specs/d.md`"
            ]
        );
        assert_eq!(d.references.code, ["`src/pending/x.rs`"]);
    }

    #[test]
    fn a_table_row_skips_code_spans_with_spaces() {
        let content = "## References\n\n| Artifact | Location |\n|---|---|\n| Code | `src/server.rs` serves `GET /health` |\n";
        let d = parse_arrow_doc(content, Path::new("docs/arrows/a.md"));
        assert_eq!(d.references.code, ["`src/server.rs`"]);
    }

    #[test]
    fn a_table_row_label_names_one_section() {
        for (label, want) in [
            ("HLD sections", Some("HLD")),
            ("High-level design", Some("HLD")),
            ("High level design", Some("HLD")),
            ("LLD", Some("LLD")),
            ("Design doc", Some("LLD")),
            ("EARS specs", Some("EARS")),
            ("Tests / Evals", Some("Tests")),
            ("Source", Some("Code")),
            ("Design spec", None),
            ("Decision docs", None),
            ("Artifact", None),
        ] {
            assert_eq!(table_row_section(label), want, "{label}");
        }
    }

    #[test]
    fn reference_spans_under_a_variant_heading_carry_the_canonical_section() {
        let content = "## References\n\n### Tests / Evals\n- evals/core.json\n\n### Other\n- docs/other.md\n\n### Tests / Code\n- src/both.rs\n";
        let spans = arrow_reference_spans(content);
        let got: Vec<(&str, &str)> = spans
            .iter()
            .map(|s| (s.section.as_str(), s.path.as_str()))
            .collect();
        assert_eq!(got, vec![("Tests", "evals/core.json")]);
        let at = content.find("evals/core.json").unwrap();
        assert_eq!(spans[0].byte_range, at..at + "evals/core.json".len());
    }

    // ── LLD parser ─────────────────────────────────────────────────────

    fn lld(content: &str) -> LldDoc {
        parse_lld(content, Path::new("<inline>.md"))
    }

    #[test]
    fn lld_with_no_decisions_section_yields_empty() {
        let content = "\
# LLD: auth

## Context and Design Philosophy

Some prose.

## Plugin Structure

Some prose.
";
        let d = lld(content);
        assert!(d.decisions.is_empty(), "{:?}", d.decisions);
    }

    #[test]
    fn lld_collects_spec_lines_with_status_and_line_numbers() {
        let d = lld("\
# Design: auth

- [x] **AUTH-001**: done.
- [ ] **AUTH-002**: open.
- [D] **AUTH-003**: deferred.

## Decisions & Alternatives

| Decision | Chosen | Alternatives | Rationale |
| --- | --- | --- | --- |
| Storage | PostgreSQL | SQLite | Infra |
");
        let got: Vec<(&str, SpecStatus, usize)> = d
            .spec_lines
            .iter()
            .map(|s| (s.id.as_str(), s.status, s.line))
            .collect();
        assert_eq!(
            got,
            vec![
                ("AUTH-001", SpecStatus::Implemented, 3),
                ("AUTH-002", SpecStatus::Open, 4),
                ("AUTH-003", SpecStatus::Deferred, 5),
            ]
        );
        assert_eq!(d.spec_lines[0].text, "done.");
        assert_eq!(d.decisions.len(), 1, "decisions table still parsed");
    }

    #[test]
    fn lld_ignores_mentions_examples_and_invalid_ids() {
        let d = lld("\
See AUTH-001 for details, and **AUTH-002** too.

```markdown
- [x] **AUTH-003**: backtick-fenced example.
```

~~~
- [x] **AUTH-004**: tilde-fenced example.
~~~

<!--
- [x] **AUTH-005**: commented out.
-->

- [x] **CORE-ABC**: not a valid ID.
");
        assert!(d.spec_lines.is_empty(), "got {:?}", d.spec_lines);
    }

    #[test]
    fn lld_extracts_single_decision_row() {
        let content = "\
## Decisions & Alternatives

| Decision | Chosen | Alternatives | Rationale |
| --- | --- | --- | --- |
| Storage layer | PostgreSQL | SQLite, DynamoDB | Existing infra |
";
        let d = lld(content);
        assert_eq!(d.decisions.len(), 1);
        assert_eq!(d.decisions[0].decision, "Storage layer");
        assert_eq!(d.decisions[0].chosen, "PostgreSQL");
        assert_eq!(d.decisions[0].alternatives, "SQLite, DynamoDB");
        assert_eq!(d.decisions[0].rationale, "Existing infra");
        assert!(!d.decisions[0].inferred);
    }

    #[test]
    fn lld_detects_inferred_marker_in_any_cell() {
        let content = "\
## Decisions & Alternatives

| Decision | Chosen | Alternatives | Rationale |
| --- | --- | --- | --- |
| Session store | Redis | DB table | Latency [inferred] |
| Cache key shape | Hash | Plain | Avoid collisions |
";
        let d = lld(content);
        assert_eq!(d.decisions.len(), 2);
        assert!(d.decisions[0].inferred);
        assert!(!d.decisions[1].inferred);
    }

    #[test]
    fn lld_stops_capturing_at_next_h2() {
        let content = "\
## Decisions & Alternatives

| Decision | Chosen | Alternatives | Rationale |
| --- | --- | --- | --- |
| A | B | C | D |

## Open Questions

| not | a | decision | row |
| --- | --- | --- | --- |
| should | not | be | captured |
";
        let d = lld(content);
        assert_eq!(d.decisions.len(), 1);
        assert_eq!(d.decisions[0].decision, "A");
    }

    #[test]
    fn lld_accepts_decisions_and_alternatives_alt_spelling() {
        // Some authors write "Decisions and Alternatives" (no ampersand).
        let content = "\
## Decisions and Alternatives

| Decision | Chosen | Alternatives | Rationale |
| --- | --- | --- | --- |
| X | Y | Z | because |
";
        let d = lld(content);
        assert_eq!(d.decisions.len(), 1);
    }

    #[test]
    fn lld_pads_short_rows_to_column_count() {
        // pulldown-cmark pads rows that have fewer cells than the header
        // to match the header column count (GFM spec §4.10). A two-cell
        // row in a four-column table becomes ["short", "row", "", ""].
        let content = "\
## Decisions & Alternatives

| Decision | Chosen | Alternatives | Rationale |
| --- | --- | --- | --- |
| short | row |
| Valid | Row | Yes | Indeed |
";
        let d = lld(content);
        assert_eq!(d.decisions.len(), 2);
        assert_eq!(d.decisions[0].decision, "short");
        assert!(
            d.decisions[0].alternatives.is_empty(),
            "{:?}",
            d.decisions[0].alternatives
        );
        assert_eq!(d.decisions[1].decision, "Valid");
    }

    fn loaded(content: &str) -> Vec<(String, usize)> {
        parse(content)
            .specs
            .into_iter()
            .map(|s| (s.id.as_str().to_owned(), s.line))
            .collect()
    }

    fn owned(pairs: &[(&str, usize)]) -> Vec<(String, usize)> {
        pairs.iter().map(|(id, l)| ((*id).to_owned(), *l)).collect()
    }

    #[test]
    fn spec_lines_in_fences_are_not_loaded() {
        let content = "\
- [x] **A-1**: before
```
- [x] **F-1**: backtick fence
```
~~~
- [x] **F-2**: tilde fence
~~~
```markdown
- [x] **F-3**: info string
```
  ```
- [x] **F-4**: indented fence
  ```
- [x] **A-2**: after
";
        assert_eq!(loaded(content), owned(&[("A-1", 1), ("A-2", 14)]));
    }

    #[test]
    fn longer_fence_is_not_closed_by_shorter_or_other_char() {
        let content = "\
````
```
- [x] **F-1**: inside
~~~~
- [x] **F-2**: still inside
````
- [x] **A-1**: after
";
        assert_eq!(loaded(content), owned(&[("A-1", 7)]));
    }

    #[test]
    fn fence_closer_rules() {
        // A longer run closes a shorter fence; trailing whitespace is fine.
        assert_eq!(
            loaded("```\n- [x] **F-1**: f\n````  \n- [x] **A-1**: a\n"),
            owned(&[("A-1", 4)])
        );
        // A run followed by text is not a closer, so the fence stays open.
        assert_eq!(
            loaded("```\n```x\n- [x] **F-1**: f\n```\n- [x] **A-1**: a\n"),
            owned(&[("A-1", 5)])
        );
    }

    #[test]
    fn fences_and_comments_ignore_each_other_markers() {
        assert_eq!(
            loaded("```\n<!--\n```\n- [x] **A-1**: a\n"),
            owned(&[("A-1", 4)])
        );
        assert_eq!(
            loaded("<!--\n```\n-->\n- [x] **A-1**: a\n"),
            owned(&[("A-1", 4)])
        );
    }

    #[test]
    fn fence_or_comment_inside_frontmatter_hides_nothing() {
        let content = "\
---
prefix: A
note: |
  ```sh
  <!--
---
- [x] **A-1**: real
```
- [x] **F-1**: fenced
```
- [x] **A-2**: real
";
        assert_eq!(loaded(content), owned(&[("A-1", 7), ("A-2", 11)]));
        assert_eq!(parse(content).prefix.as_deref(), Some("A"));
    }

    #[test]
    fn empty_html_comments_close_on_their_own_line() {
        assert_eq!(
            loaded("<!-->\n- [x] **A-1**: a\n<!--->\n- [x] **A-2**: b\n"),
            owned(&[("A-1", 2), ("A-2", 4)])
        );
    }

    #[test]
    fn inline_triple_backticks_do_not_open_a_fence() {
        let content = "Use ```x``` inline.\n```x```\n- [x] **A-1**: loaded\n";
        assert_eq!(loaded(content), owned(&[("A-1", 3)]));
    }

    #[test]
    fn spec_lines_in_html_comments_are_not_loaded() {
        let content = "\
<!--
- [x] **C-1**: multi-line comment
-->
<!-- - [x] **C-2**: one-line comment -->
- [x] **A-1**: after <!-- trailing note -->
Prose mentioning `<!--` mid-line.
- [x] **A-2**: still loaded
";
        assert_eq!(loaded(content), owned(&[("A-1", 5), ("A-2", 7)]));
    }

    #[test]
    fn unterminated_fence_or_comment_hides_nothing() {
        assert_eq!(
            loaded("```\n- [x] **A-1**: after a stray fence\n"),
            owned(&[("A-1", 2)])
        );
        assert_eq!(
            loaded("<!--\n- [x] **A-1**: after a stray comment\n"),
            owned(&[("A-1", 2)])
        );
    }

    #[test]
    fn stray_opener_does_not_unmask_later_blocks() {
        let fence = "~~~~\nstray\n```\n- [ ] **A-1**: example\n```\n- [ ] **A-1**: real\n";
        assert_eq!(loaded(fence), owned(&[("A-1", 6)]));
        assert_eq!(
            loaded("<!-- TODO\n```\n- [ ] **A-1**: example\n```\n- [ ] **A-1**: real\n"),
            owned(&[("A-1", 5)])
        );
        let id = SpecId::parse("A-1").unwrap();
        assert_eq!(
            update_spec_text_in_text(fence, &id, "new").as_deref(),
            Some("~~~~\nstray\n```\n- [ ] **A-1**: example\n```\n- [ ] **A-1**: new\n")
        );
    }

    #[test]
    fn fenced_lld_and_artifacts_are_ignored() {
        let content = "\
```
**LLD**: docs/llds/example.md
**Implementing artifacts**:
- src/example.rs
```
";
        let sf = parse(content);
        assert_eq!(sf.lld, None);
        assert!(sf.implementing_artifacts.is_empty(), "{sf:?}");
    }

    #[test]
    fn fence_inside_artifacts_list_does_not_end_it() {
        let content = "\
**Implementing artifacts**:
- src/a.rs
```
- example only
```
- src/b.rs
";
        let sf = parse(content);
        assert_eq!(
            sf.implementing_artifacts,
            vec![PathBuf::from("src/a.rs"), PathBuf::from("src/b.rs")]
        );
    }

    #[test]
    fn many_unclosed_openers_are_read_in_linear_time() {
        let n = 20_000;
        let comments = "<!--\n".repeat(n);
        // An info string keeps each fence line from closing the one before.
        let fences = "```x\n".repeat(n);
        for content in [fences, comments] {
            let started = std::time::Instant::now();
            let hidden = hidden_lines(&content);
            assert!(
                started.elapsed() < std::time::Duration::from_secs(1),
                "{:?}",
                started.elapsed()
            );
            assert_eq!(hidden.len(), n);
        }
    }

    #[test]
    fn spec_line_matches_skips_hidden_lines() {
        let content = "- [x] **A-1**: a\n```\n- [x] **F-1**: f\n```\n- [ ] **A-2**: b\n";
        let found: Vec<(usize, String)> = spec_line_matches(content)
            .map(|(idx, m)| (idx, m.id.as_str().to_owned()))
            .collect();
        assert_eq!(found, vec![(0, "A-1".to_owned()), (4, "A-2".to_owned())]);
    }

    #[test]
    fn update_spec_status_skips_fenced_example_of_same_id() {
        let content = "\
```
- [ ] **AUTH-001**: example
```
- [ ] **AUTH-001**: real
";
        let id = SpecId::parse("AUTH-001").unwrap();
        let updated = update_spec_status_in_text(content, &id, SpecStatus::Implemented).unwrap();
        assert_eq!(
            updated,
            "```\n- [ ] **AUTH-001**: example\n```\n- [x] **AUTH-001**: real\n"
        );
    }

    #[test]
    fn update_spec_text_skips_commented_example_of_same_id() {
        let content = "<!--\n- [x] **AUTH-001**: old\n-->\n- [x] **AUTH-001**: old";
        let id = SpecId::parse("AUTH-001").unwrap();
        let updated = update_spec_text_in_text(content, &id, "new").unwrap();
        assert_eq!(
            updated,
            "<!--\n- [x] **AUTH-001**: old\n-->\n- [x] **AUTH-001**: new"
        );
    }

    #[test]
    fn update_returns_none_when_only_a_fenced_example_exists() {
        let content = "```\n- [ ] **AUTH-001**: example\n```\n";
        let id = SpecId::parse("AUTH-001").unwrap();
        assert_eq!(
            update_spec_status_in_text(content, &id, SpecStatus::Open),
            None
        );
        assert_eq!(update_spec_text_in_text(content, &id, "x"), None);
    }

    #[test]
    fn update_spec_status_replaces_marker() {
        let content =
            "- [ ] **AUTH-001**: users shall log in.\n- [x] **AUTH-002**: sessions expire.\n";
        let id = SpecId::parse("AUTH-001").unwrap();
        let updated = update_spec_status_in_text(content, &id, SpecStatus::Implemented).unwrap();
        assert!(updated.contains("- [x] **AUTH-001**: users shall log in."));
        assert!(updated.contains("- [x] **AUTH-002**: sessions expire."));
        assert!(updated.ends_with('\n'));
    }

    #[test]
    fn update_spec_status_returns_none_when_id_not_found() {
        let content = "- [ ] **AUTH-001**: text.\n";
        let id = SpecId::parse("AUTH-999").unwrap();
        assert!(update_spec_status_in_text(content, &id, SpecStatus::Open).is_none());
    }

    #[test]
    fn parse_spec_file_extracts_yaml_frontmatter_prefix() {
        let content = "---\nprefix: AUTH\n---\n- [ ] **AUTH-001**: text.\n";
        let path = std::path::Path::new("auth-specs.md");
        let sf = parse_spec_file(content, path);
        assert_eq!(sf.prefix.as_deref(), Some("AUTH"));
        assert_eq!(sf.specs.len(), 1);
    }

    #[test]
    fn a_blank_spec_file_prefix_is_no_prefix() {
        let sf = parse_spec_file(
            "---\nprefix:  \n---\n- [ ] **AUTH-001**: text.\n",
            std::path::Path::new("auth-specs.md"),
        );
        assert_eq!(sf.prefix, None);
    }

    #[test]
    fn parse_spec_file_no_frontmatter_yields_none_prefix() {
        let content = "- [ ] **AUTH-001**: text.\n";
        let path = std::path::Path::new("auth-specs.md");
        let sf = parse_spec_file(content, path);
        assert!(sf.prefix.is_none());
    }

    #[test]
    fn parse_spec_file_frontmatter_without_prefix_key_yields_none() {
        let content = "---\ntitle: Auth\n---\n- [ ] **AUTH-001**: text.\n";
        let path = std::path::Path::new("auth-specs.md");
        let sf = parse_spec_file(content, path);
        assert!(sf.prefix.is_none());
    }

    #[test]
    fn update_spec_status_preserves_trailing_newline() {
        let with_newline = "- [ ] **AUTH-001**: text.\n";
        let without_newline = "- [ ] **AUTH-001**: text.";
        let id = SpecId::parse("AUTH-001").unwrap();
        let updated_with =
            update_spec_status_in_text(with_newline, &id, SpecStatus::Deferred).unwrap();
        let updated_without =
            update_spec_status_in_text(without_newline, &id, SpecStatus::Deferred).unwrap();
        assert!(updated_with.ends_with('\n'));
        assert!(!updated_without.ends_with('\n'));
    }

    // ── Decision doc parser ────────────────────────────────────────────

    #[test]
    fn parse_decision_doc_extracts_h1_title() {
        let content = "# Session Storage Strategy\n\nWe chose Redis because…\n";
        let doc = parse_decision_doc(
            content,
            Path::new("docs/decisions/session.md"),
            DecisionScope::Project,
        );
        assert_eq!(doc.title, "Session Storage Strategy");
        assert_eq!(doc.scope, DecisionScope::Project);
    }

    #[test]
    fn parse_decision_doc_trims_whitespace_in_title() {
        let content = "#   Spaced Title  \n\nProse.\n";
        let doc = parse_decision_doc(content, Path::new("foo.md"), DecisionScope::Project);
        assert_eq!(doc.title, "Spaced Title");
    }

    #[test]
    fn parse_decision_doc_returns_empty_title_when_no_h1() {
        let content = "## Not an H1\n\nSome prose.\n";
        let doc = parse_decision_doc(content, Path::new("foo.md"), DecisionScope::Project);
        assert!(
            doc.title.is_empty(),
            "expected empty title, got {:?}",
            doc.title
        );
    }

    #[test]
    fn parse_decision_doc_node_scope_is_preserved() {
        let content = "# Token Format\n";
        let doc = parse_decision_doc(
            content,
            Path::new("docs/intent/auth/decisions/token.md"),
            DecisionScope::Node {
                segment: "auth".to_owned(),
            },
        );
        assert_eq!(
            doc.scope,
            DecisionScope::Node {
                segment: "auth".to_owned()
            }
        );
    }

    // ── Leading byte-order mark ────────────────────────────────────────

    #[test]
    fn raw_buffer_scan_with_bom_skips_frontmatter_and_fences_like_discovery() {
        let content =
            "\u{feff}---\nnote: |\n  ```sh\n---\n- [x] **A-1**: real\n```\n- [x] **F-1**: f\n```\n";
        let found: Vec<(usize, String)> = spec_line_matches(content)
            .map(|(idx, m)| (idx, m.id.as_str().to_owned()))
            .collect();
        assert_eq!(found, vec![(4, "A-1".to_owned())]);
    }

    #[test]
    fn raw_buffer_scan_sees_a_first_line_spec_behind_a_bom() {
        let content = "\u{feff}- [x] **A-1**: a\n- [ ] **A-2**: b\n";
        let found: Vec<(usize, String)> = spec_line_matches(content)
            .map(|(idx, m)| (idx, m.id.as_str().to_owned()))
            .collect();
        assert_eq!(found, vec![(0, "A-1".to_owned()), (1, "A-2".to_owned())]);
    }

    #[test]
    fn spec_line_match_ranges_index_the_raw_line_with_its_bom() {
        let line = "\u{feff}- [x] **A-1**: a";
        let m = find_spec_line_match(line).unwrap();
        assert_eq!(&line[m.id_byte_range.clone()], "A-1");
        assert_eq!(&line[m.marker_byte_range.clone()], "x");
    }

    #[test]
    fn rewriting_a_first_line_spec_keeps_the_bom() {
        let id = SpecId::parse("A-1").unwrap();
        let content = "\u{feff}- [ ] **A-1**: a\n- [ ] **A-2**: b\n";
        assert_eq!(
            update_spec_status_in_text(content, &id, SpecStatus::Implemented).as_deref(),
            Some("\u{feff}- [x] **A-1**: a\n- [ ] **A-2**: b\n")
        );
        assert_eq!(
            update_spec_text_in_text(content, &id, "new").as_deref(),
            Some("\u{feff}- [ ] **A-1**: new\n- [ ] **A-2**: b\n")
        );
    }

    #[test]
    fn bom_before_frontmatter_keeps_prefix_and_line_numbers() {
        let sf = parse("\u{feff}---\nprefix: CORE\n---\n- [ ] **CORE-001**: x\n");
        assert_eq!(sf.prefix.as_deref(), Some("CORE"));
        assert_eq!(sf.specs.len(), 1);
        assert_eq!(sf.specs[0].line, 4);
    }

    #[test]
    fn bom_before_a_first_line_spec_still_loads_it() {
        let sf = parse("\u{feff}- [x] **CORE-001**: x\n");
        assert_eq!(sf.specs.len(), 1);
        assert_eq!(sf.specs[0].id.as_str(), "CORE-001");
        assert_eq!(sf.specs[0].line, 1);
    }

    #[test]
    fn bom_before_a_first_line_fence_still_opens_it() {
        assert_eq!(
            loaded("\u{feff}```\n- [x] **F-1**: f\n```\n- [x] **A-1**: a\n"),
            owned(&[("A-1", 4)])
        );
    }

    #[test]
    fn non_leading_zero_width_no_break_space_is_content() {
        let sf = parse("- [x] **CORE-001**: a\u{feff}b\n");
        assert_eq!(sf.specs[0].text, "a\u{feff}b");
    }

    #[test]
    fn bom_before_decision_doc_title_keeps_title() {
        let doc = parse_decision_doc(
            "\u{feff}# Token storage\n\nBody.\n",
            Path::new("docs/decisions/token.md"),
            DecisionScope::Project,
        );
        assert_eq!(doc.title, "Token storage");
    }

    #[test]
    fn bom_before_lld_and_arrow_doc_changes_nothing() {
        let lld_text = "## Decisions & Alternatives\n\n| Decision | Chosen | Alternatives | Rationale |\n| --- | --- | --- | --- |\n| Storage | PostgreSQL | SQLite | Infra |\n";
        let d = lld(&format!("\u{feff}{lld_text}"));
        assert_eq!(d.decisions.len(), 1);
        assert_eq!(d.decisions[0].chosen, "PostgreSQL");

        let arrow_text = "## References\n\n### LLD\n\n- docs/llds/auth.md\n";
        let a = arrow(&format!("\u{feff}{arrow_text}"));
        assert_eq!(a.references.lld, vec!["docs/llds/auth.md".to_owned()]);
    }
}
