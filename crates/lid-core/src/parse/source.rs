//! Scan source files for `@spec` citations.
//!
//! Walks a directory tree honouring `.gitignore` (via the `ignore` crate)
//! and extracts every `@spec SPEC-ID, SPEC-ID, …` reference. Only the
//! citation list directly after each `@spec` keyword counts: a run of
//! spec-shaped IDs separated by commas and/or whitespace, ending at the
//! first token that is not an ID. Punctuation glued to an ID (`A-1:`,
//! `A-1.`, `A-1)`) ends the list after that ID, which is cited.
//! ID-shaped prose before the keyword or after the list (`SHA-256`,
//! `UTF-8`, `RFC-7231`) is not a citation. The rule is lexical: an
//! ID-shaped word separated from the list by whitespace alone is part of
//! the list (`@spec A-1 SHA-256` cites `SHA-256`). This
//! is deliberately narrower than the upstream Node reference
//! implementation (`coherence-check.mjs`), which takes every spec-shaped
//! identifier on an `@spec` line.
//!
//! In recognised source files the `@spec` keyword must also sit inside a
//! comment ([`find_citation_lists_in_source_text`]), so a mention inside a
//! string literal is not a citation. [`find_citations_in_line`] is the
//! keyword-only rule, which still applies to prose files.
//!
//! JSON has no comments, so a `.json` file cites through data instead: each
//! string in a `"spec_ids": [...]` array is a citation
//! ([`find_spec_ids_citations`]), and `@spec` text there is not.
//! [`find_citations_in_text`] applies the right rule for a file's path.
//!
//! Because the regex engine in `regex` has no negative lookahead, we
//! anchor each candidate ID with `\b…\b` word boundaries and post-
//! filter by requiring at least one digit. That excludes both `A-Z`
//! pseudo-matches and accidental CamelCase hits such as `GSI-ByX`.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use ignore::WalkBuilder;
use regex::Regex;

use crate::model::{ArrowDoc, CitationKind, SpecCitation, SpecId};

/// An `@spec` keyword and the citation list that directly follows it.
///
/// The `\b` after `@spec` rejects `@specification`; the keyword must be
/// followed by whitespace. The `list` group is a run of ID-shaped tokens
/// separated by commas and/or whitespace, so it stops at the first token
/// that is not an ID (`—`, `:`, `*/`, a lowercase word, …).
#[allow(clippy::expect_used)] // constant pattern; compilation is infallible
static CITATION_LIST_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"@spec\b\s+(?P<list>[A-Z][A-Z0-9]*(?:-[A-Z0-9]+)+\b(?:(?:\s*,\s*|\s+)[A-Z][A-Z0-9]*(?:-[A-Z0-9]+)+\b)*)",
    )
    .expect("CITATION_LIST_RE compiles")
});

/// A `"spec_ids"` key and the run of JSON strings in the array after it.
///
/// Whitespace, newlines included, may separate the key, `:`, `[` and the
/// elements; elements are separated by commas and/or whitespace. The run
/// ends at the first token that is not a complete string (`]`, a number,
/// `{`, an unterminated string, end of input). Whether the key's opening
/// quote is escaped is checked by the caller.
#[allow(clippy::expect_used)] // constant pattern; compilation is infallible
static SPEC_IDS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#""spec_ids"\s*:\s*\[(?P<list>(?:\s*"(?:[^"\\\n]|\\.)*"\s*,?)*)"#)
        .expect("SPEC_IDS_RE compiles")
});

/// One JSON string literal: the text between the quotes.
#[allow(clippy::expect_used)] // constant pattern; compilation is infallible
static JSON_STRING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#""(?P<body>(?:[^"\\\n]|\\.)*)""#).expect("JSON_STRING_RE compiles")
});

/// Unanchored counterpart to the spec-ID pattern in `SpecId::parse`.
///
/// Word-bounded on both sides so mid-identifier hits in CamelCase
/// (`GSI-ByReminderDue`) are excluded. The digit-presence post-filter
/// happens after the match.
#[allow(clippy::expect_used)] // constant pattern; compilation is infallible
static SPEC_ID_IN_TEXT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b[A-Z][A-Z0-9]*(?:-[A-Z0-9]+)+\b").expect("SPEC_ID_IN_TEXT_RE compiles")
});

/// Decides whether a repo-relative path is a test, code, a spec or other.
///
/// The built-in conventions (see `docs/project-layout.md`) apply unless an arrow doc
/// declares the path: a file or directory listed under `### Tests` or
/// `### Code` in its `## References`. The order is declared test, then
/// conventional test, then declared code, then the conventions, so a
/// declaration moves a file up the order Other < Code < Test (a spec file
/// changes only when declared), and a directory listed as Code keeps the
/// tests inside it.
///
/// [`PathClassifier::default`] applies the conventions alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathClassifier {
    tests: Vec<PathBuf>,
    code: Vec<PathBuf>,
}

impl PathClassifier {
    /// The declarations in every arrow doc's `### Tests` and `### Code`
    /// lists.
    ///
    /// Each bullet is read with [`arrow_ref_path`], so decorations such as
    /// `` `e2e/` — browser suite `` resolve and prose bullets are skipped.
    /// Absolute paths are skipped too, since every entry is relative to the
    /// repo root.
    ///
    /// [`arrow_ref_path`]: crate::parse::markdown::arrow_ref_path
    #[must_use]
    pub fn from_arrow_docs(docs: &[ArrowDoc]) -> Self {
        Self {
            tests: declared_paths(docs.iter().flat_map(|d| &d.references.tests)),
            code: declared_paths(docs.iter().flat_map(|d| &d.references.code)),
        }
    }

    /// The paths the arrow docs declare as tests or code, relative to the
    /// repo root: each covers the file it names and everything under it.
    pub fn declared(&self) -> impl Iterator<Item = &Path> {
        self.tests.iter().chain(&self.code).map(PathBuf::as_path)
    }

    /// The kind of the file at `rel`, a path relative to the repo root.
    ///
    /// An entry covers the file it names and everything under a directory
    /// it names, compared component by component: `scenarios` covers
    /// `scenarios/a.yaml` but not `scenarios-old/a.yaml`.
    #[must_use]
    pub fn classify(&self, rel: &Path) -> CitationKind {
        let declared = |entries: &[PathBuf]| entries.iter().any(|e| rel.starts_with(e));
        if declared(&self.tests) {
            return CitationKind::Test;
        }
        match classify_path(rel) {
            CitationKind::Test => CitationKind::Test,
            _ if declared(&self.code) => CitationKind::Code,
            kind => kind,
        }
    }
}

fn declared_paths<'a>(bullets: impl Iterator<Item = &'a String>) -> Vec<PathBuf> {
    bullets
        .filter_map(|raw| crate::parse::markdown::arrow_ref_path(raw))
        .map(|path| path.trim_start_matches("./").trim_end_matches('/'))
        .filter(|path| !path.is_empty() && !Path::new(path).has_root())
        .map(PathBuf::from)
        .collect()
}

/// A directory with its own `docs/arrows/index.yaml` is another LID
/// project (a test fixture, a vendored example): its citations are its own.
fn is_lid_project(dir: &Path) -> bool {
    dir.join("docs/arrows/index.yaml").is_file()
}

/// Whether `path` lies inside a LID project nested below `root`: some
/// directory strictly between them holds its own `docs/arrows/index.yaml`.
/// [`scan_path`] skips such files; a front end that checks one file
/// on its own must skip them too. A `path` outside `root` is not nested.
#[must_use]
pub fn in_nested_project(root: &Path, path: &Path) -> bool {
    path.parent().is_some_and(|parent| {
        parent
            .ancestors()
            .take_while(|dir| *dir != root && dir.starts_with(root))
            .any(is_lid_project)
    })
}

/// Whether [`scan_path_with`] on `root` would read the file at `path`,
/// which need not exist (an unsaved buffer): it is under `root`, not in a
/// nested LID project, not hidden, and not ignored by a `.ignore` file or,
/// in a git repository, a `.gitignore` file, `.git/info/exclude` or the
/// global excludes, including those above `root`.
#[must_use]
pub fn would_scan(root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else {
        return false;
    };
    if rel.as_os_str().is_empty() || in_nested_project(root, path) {
        return false;
    }
    if rel
        .components()
        .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
    {
        return false;
    }
    let dirs: Vec<&Path> = path.ancestors().skip(1).collect();
    // `.gitignore` rules count only up to the repository's own folder, the
    // nearest one holding `.git`, as the walker reads them.
    let git_root = dirs.iter().position(|d| d.join(".git").exists());
    let git_dirs = git_root.map_or(&[][..], |i| &dirs[..=i]);
    // As the walker ranks them: any `.ignore` before any `.gitignore`, then
    // the repository's `.git/info/exclude`, then the global excludes; within
    // each kind the deepest file that matches decides.
    for (name, scope) in [(".ignore", &dirs[..]), (".gitignore", git_dirs)] {
        for dir in scope {
            let file = dir.join(name);
            if !file.is_file() {
                continue;
            }
            let (matcher, _) = ignore::gitignore::Gitignore::new(&file);
            match matcher.matched_path_or_any_parents(path, false) {
                ignore::Match::Ignore(_) => return false,
                ignore::Match::Whitelist(_) => return true,
                ignore::Match::None => {}
            }
        }
    }
    if let Some(repo) = git_root.map(|i| dirs[i]) {
        let mut exclude = ignore::gitignore::GitignoreBuilder::new(repo);
        // A missing or unreadable exclude file adds no rules, as in the walk.
        let _ = exclude.add(repo.join(".git/info/exclude"));
        let exclude = exclude
            .build()
            .unwrap_or_else(|_| ignore::gitignore::Gitignore::empty());
        // The global matcher has no root, so it is given the path relative
        // to the repository.
        let (global, _) = ignore::gitignore::Gitignore::global();
        let in_repo = path.strip_prefix(repo).unwrap_or(path);
        for (matcher, path) in [(&exclude, path), (&global, in_repo)] {
            match matcher.matched_path_or_any_parents(path, false) {
                ignore::Match::Ignore(_) => return false,
                ignore::Match::Whitelist(_) => return true,
                ignore::Match::None => {}
            }
        }
    }
    true
}

/// Walk `root` and collect every `@spec` citation in source files, with
/// the built-in conventions deciding each citation's kind.
///
/// Skips nested LID projects (directories with their own
/// `docs/arrows/index.yaml`). Honours `.gitignore` and `.ignore`, and skips
/// files that aren't valid UTF-8. Citations are returned sorted by
/// `(file, line)`; several citations on one line keep their textual order.
#[must_use]
pub fn scan_path(root: &Path) -> Vec<SpecCitation> {
    scan_path_with(root, &PathClassifier::default())
}

/// Walk `root` and collect every `@spec` citation in source files, with
/// `classifier` deciding each citation's kind.
///
/// Skips nested LID projects (directories with their own
/// `docs/arrows/index.yaml`). Honours `.gitignore` and `.ignore`, and skips files that aren't valid
/// UTF-8 (binaries, byte-sequences). Errors during walking are silently
/// ignored — this is best-effort discovery, not validation.
///
/// Citations are returned sorted by `(file, line)`; several citations on
/// one line keep their textual order.
#[must_use]
pub(crate) fn scan_path_with(root: &Path, classifier: &PathClassifier) -> Vec<SpecCitation> {
    let mut out = Vec::new();
    let root_buf = root.to_path_buf();
    let walk = WalkBuilder::new(root)
        .filter_entry(move |e| {
            e.path() == root_buf
                || !e.file_type().is_some_and(|t| t.is_dir())
                || !is_lid_project(e.path())
        })
        .build();
    for result in walk {
        let Ok(entry) = result else { continue };
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let path = entry.path();
        let Ok(content) = std::fs::read_to_string(path) else {
            continue;
        };
        // Classify on the path inside the repo: directories above the
        // root (`~/test/project`, `/builds/tests/…`) must not turn code
        // into tests. A file given as `root` strips to an empty path, so
        // it is classified by its name alone.
        let classify_as = path
            .strip_prefix(root)
            .ok()
            .filter(|rel| !rel.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new(entry.file_name()));
        let kind = classifier.classify(classify_as);
        scan_content_classified(&content, path, classify_as, kind, &mut out);
    }
    sort_citations(&mut out);
    out
}

/// Order citations by `(file, line)`. The walk yields entries in filesystem
/// order, which varies by platform; the sort is stable so same-line
/// citations keep their textual order.
fn sort_citations(citations: &mut [SpecCitation]) {
    citations.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));
}

/// Scan a single in-memory string and append any citations to `out`.
///
/// The citation kind is decided from `path` as given by the built-in
/// conventions, so pass a path relative to the repo root. Each citation's
/// `file` is `path` as given.
pub fn scan_content(content: &str, path: &Path, out: &mut Vec<SpecCitation>) {
    scan_content_classified(content, path, path, classify_path(path), out);
}

/// [`scan_content`], recording `file` and `kind` on each citation and
/// choosing the comment syntax from `syntax_from`.
fn scan_content_classified(
    content: &str,
    file: &Path,
    syntax_from: &Path,
    kind: CitationKind,
    out: &mut Vec<SpecCitation>,
) {
    out.extend(
        find_citations_in_text(syntax_from, content)
            .into_iter()
            .map(|c| SpecCitation {
                id: c.id,
                file: file.to_path_buf(),
                line: c.line + 1,
                kind,
            }),
    );
}

/// One citation in a whole text. Returned by [`find_citations_in_text`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextCitation {
    /// 0-based index into `text.lines()`.
    pub line: usize,
    pub id: SpecId,
    /// Byte offsets of the ID within that line (without quotes in JSON).
    pub byte_range: std::ops::Range<usize>,
}

/// Every citation in `text`, the content of the file at `path`, sorted by
/// line and then column.
///
/// For a `.json` file (extension compared case-sensitively, as for the
/// comment syntaxes) that is exactly [`find_spec_ids_citations`]. For any
/// other file it is the IDs of [`find_citation_lists_in_source_text`].
/// Only the extension of `path` is used.
#[must_use]
pub fn find_citations_in_text(path: &Path, text: &str) -> Vec<TextCitation> {
    if is_json(path) {
        return find_spec_ids_citations(text);
    }
    let syntax = comment_syntax_for(path);
    let mut carry = Carry::Code;
    text.lines()
        .enumerate()
        .flat_map(|(line, l)| {
            citation_lists_carried(l, syntax, &mut carry)
                .into_iter()
                .flat_map(|list| list.ids)
                .map(move |c| TextCitation {
                    line,
                    id: c.id,
                    byte_range: c.byte_range,
                })
        })
        .collect()
}

/// Every spec ID cited by a `"spec_ids"` array in the JSON `text`, in
/// order.
///
/// The key is matched at any depth. Each element that is a string holding
/// a valid spec ID is a citation; other strings are skipped, and the first
/// element that is not a string ends the array. A `"spec_ids"` whose
/// opening quote is escaped (`\"spec_ids"`) is the tail of a longer key or
/// string and cites nothing. The text need not parse
/// as JSON: a truncated file keeps the citations before the cut. An array
/// may span lines; each citation's `line` and `byte_range` locate the ID
/// itself, without its quotes.
#[must_use]
pub fn find_spec_ids_citations(text: &str) -> Vec<TextCitation> {
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let mut out = Vec::new();
    for caps in SPEC_IDS_RE.captures_iter(text) {
        // Both groups are mandatory in the pattern, so a match always has them.
        let (Some(key), Some(list)) = (caps.get(0), caps.name("list")) else {
            continue;
        };
        if text[..key.start()].ends_with('\\') {
            continue;
        }
        for element in JSON_STRING_RE.captures_iter(list.as_str()) {
            // `body` is mandatory in the pattern.
            let Some(body) = element.name("body") else {
                continue;
            };
            // A string that is not a spec ID is skipped, not reported.
            let Ok(id) = SpecId::parse(body.as_str()) else {
                continue;
            };
            let start = list.start() + body.start();
            // `line_starts[0]` is 0, so at least one start is <= `start`.
            let line = line_starts.partition_point(|&s| s <= start) - 1;
            let offset = line_starts[line];
            out.push(TextCitation {
                line,
                id,
                byte_range: start - offset..start - offset + body.len(),
            });
        }
    }
    out
}

/// Text that looks like a citation but is not read as one, for an editor
/// hint. Returned by [`find_dropped_citations`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DroppedCitation {
    /// 0-based index into `text.lines()`.
    pub line: usize,
    /// Byte offsets within that line of the dropped text.
    pub byte_range: std::ops::Range<usize>,
    pub reason: DropReason,
}

/// Why a [`DroppedCitation`] is not a citation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropReason {
    /// An `@spec` list in a comment, inside a code span whose text starts
    /// or ends with whitespace: the sign of a stray backtick paired with a
    /// later one, rather than an example such as `` `@spec AUTH-001` ``.
    StrayCodeSpan,
    /// A string in a `spec_ids` array that is not a valid spec ID.
    InvalidSpecIdsEntry,
    /// The first element of a `spec_ids` array that is not a string: it
    /// ends the array, so later entries are not read.
    SpecIdsListEnded,
}

impl DropReason {
    /// A one-line explanation for the hint.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::StrayCodeSpan => {
                "this `@spec` is inside a code span (between backticks), so it is not a citation; check for a stray backtick"
            }
            Self::InvalidSpecIdsEntry => {
                "this `spec_ids` entry is not a valid spec ID, so it is not a citation"
            }
            Self::SpecIdsListEnded => {
                "this `spec_ids` element is not a string, so it ends the list: later entries are not citations"
            }
        }
    }
}

/// Citation-looking text in `text`, the content of the file at `path`,
/// that [`find_citations_in_text`] does not read as a citation, sorted by
/// line: an `@spec` hidden by a [stray code span](DropReason::StrayCodeSpan)
/// in a source file, and in a JSON file the `spec_ids` elements that are
/// [skipped](DropReason::InvalidSpecIdsEntry) or
/// [end the list](DropReason::SpecIdsListEnded).
///
/// An `@spec` in a code span that does not start or end with whitespace is
/// an example of the syntax and is not reported.
#[must_use]
pub fn find_dropped_citations(path: &Path, text: &str) -> Vec<DroppedCitation> {
    if is_json(path) {
        return dropped_spec_ids(text);
    }
    let Some(syntax) = comment_syntax_for(path) else {
        return Vec::new();
    };
    let mut carry = Carry::Code;
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        // The state must advance on every line.
        let segments = comment_segments(line, comment_start_carried(line, syntax, &mut carry));
        if !line.contains("@spec") {
            continue;
        }
        let stray: Vec<std::ops::Range<usize>> = segments
            .iter()
            .flat_map(|seg| {
                code_spans(&line[seg.clone()])
                    .into_iter()
                    .map(move |r| r.start + seg.start..r.end + seg.start)
            })
            .filter(|r| {
                let body = &line[r.clone()];
                body.starts_with(char::is_whitespace) || body.ends_with(char::is_whitespace)
            })
            .collect();
        for list in find_citation_lists_in_line(line) {
            let Some(last) = list.ids.last() else {
                continue;
            };
            let at = list.keyword.start;
            if segments.iter().any(|s| s.contains(&at)) && stray.iter().any(|r| r.contains(&at)) {
                out.push(DroppedCitation {
                    line: n,
                    byte_range: at..last.byte_range.end,
                    reason: DropReason::StrayCodeSpan,
                });
            }
        }
    }
    out
}

/// The `spec_ids` elements of the JSON `text` that are not citations.
fn dropped_spec_ids(text: &str) -> Vec<DroppedCitation> {
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let at = |range: std::ops::Range<usize>, reason| {
        // `line_starts[0]` is 0, so at least one start is <= `range.start`.
        let line = line_starts.partition_point(|&s| s <= range.start) - 1;
        let offset = line_starts[line];
        DroppedCitation {
            line,
            byte_range: range.start - offset..range.end - offset,
            reason,
        }
    };
    let mut out = Vec::new();
    for caps in SPEC_IDS_RE.captures_iter(text) {
        let (Some(key), Some(list)) = (caps.get(0), caps.name("list")) else {
            continue;
        };
        if text[..key.start()].ends_with('\\') {
            continue;
        }
        for element in JSON_STRING_RE.captures_iter(list.as_str()) {
            let (Some(whole), Some(body)) = (element.get(0), element.name("body")) else {
                continue;
            };
            if SpecId::parse(body.as_str()).is_err() {
                out.push(at(
                    list.start() + whole.start()..list.start() + whole.end(),
                    DropReason::InvalidSpecIdsEntry,
                ));
            }
        }
        // `]` closes the array; anything else that ends the run is an
        // element that is not a complete string.
        let rest = &text[list.end()..];
        let start = list.end() + (rest.len() - rest.trim_start().len());
        let tail = &text[start..];
        let len = tail
            .find(|c: char| c == ',' || c == ']' || c.is_whitespace())
            .unwrap_or(tail.len());
        if len > 0 && !tail.starts_with(']') {
            out.push(at(start..start + len, DropReason::SpecIdsListEnded));
        }
    }
    out
}

/// Whether the file at `path` is JSON, which cites with `spec_ids` rather
/// than `@spec`. The extension is compared case-sensitively.
#[must_use]
pub fn is_json(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()) == Some("json")
}

/// One spec-id reference within a single line, with the byte range of
/// the matched ID inside the line. Returned by [`find_citations_in_line`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineCitation {
    pub id: SpecId,
    /// Byte offsets within the source line.
    pub byte_range: std::ops::Range<usize>,
}

/// One `@spec` keyword on a line and the IDs cited after it. Returned by
/// [`find_citation_lists_in_source_text`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CitationList {
    /// Byte range of the `@spec` keyword within the line.
    pub keyword: std::ops::Range<usize>,
    /// The valid IDs in the list, in order.
    pub ids: Vec<LineCitation>,
}

/// Every `@spec` citation list on `line`: the keyword's byte range and each
/// valid ID after it.
///
/// Only IDs in the citation list directly after an `@spec` keyword count:
/// IDs separated by commas and/or whitespace, ending at the first token
/// that is not an ID. Each `@spec` on the line starts its own list.
/// ID-shaped tokens before the keyword or after the list are ignored.
/// A list whose tokens are all invalid IDs (no digit) is still returned,
/// with no IDs. Empty result for lines without `@spec`.
#[must_use]
pub(crate) fn find_citation_lists_in_line(line: &str) -> Vec<CitationList> {
    CITATION_LIST_RE
        .captures_iter(line)
        .filter_map(|caps| {
            let whole = caps.get(0)?;
            let list = caps.name("list")?;
            let ids = SPEC_ID_IN_TEXT_RE
                .find_iter(list.as_str())
                .filter(|m| m.as_str().bytes().any(|b| b.is_ascii_digit()))
                .filter_map(|m| {
                    Some(LineCitation {
                        id: SpecId::parse(m.as_str()).ok()?,
                        byte_range: list.start() + m.start()..list.start() + m.end(),
                    })
                })
                .collect();
            Some(CitationList {
                keyword: whole.start()..whole.start() + "@spec".len(),
                ids,
            })
        })
        .collect()
}

/// Extract every valid `@spec` reference on `line`, with the byte range
/// of each spec ID within `line`.
///
/// Only IDs in the citation list directly after an `@spec` keyword count:
/// IDs separated by commas and/or whitespace, ending at the first token
/// that is not an ID. Each `@spec` on the line starts its own list.
///
/// This is the keyword-only rule: it does not check that the keyword is
/// in a comment. For a known file, use [`find_citations_in_text`].
#[must_use]
pub fn find_citations_in_line(line: &str) -> Vec<LineCitation> {
    find_citation_lists_in_line(line)
        .into_iter()
        .flat_map(|l| l.ids)
        .collect()
}

/// [`find_citation_lists_in_line`] for a line of the file at `path`, read
/// on its own: the line-local form of [`find_citation_lists_in_source_text`].
///
/// In a recognised source file (by extension) an `@spec` counts only
/// inside a comment: after the line's first comment opener that is not
/// inside a string literal, or on a block-comment continuation line
/// starting with `*`. `s = "# @spec A-1"` cites nothing; `x = 1  # @spec
/// A-1` cites `A-1`. Markdown, YAML and unknown extensions keep the
/// keyword-only rule. Only the extension of `path` is used, so absolute
/// and repo-relative paths give the same result.
///
/// The check is line-local: a line inside a multi-line string or a block
/// comment is judged on its own.
///
/// A `.json` file has no comments, so every `@spec` in it is inside a
/// string: it cites nothing, and the result is always empty. JSON cites
/// through `spec_ids` instead ([`find_citations_in_text`]).
#[cfg(test)]
fn find_citation_lists_in_source_line(path: &Path, line: &str) -> Vec<CitationList> {
    if is_json(path) {
        return Vec::new();
    }
    citation_lists_with(line, comment_syntax_for(path))
}

/// Every citation list in `text`, the content of the file at `path`, with
/// its 0-based line, following strings and block comments that span lines.
///
/// In a recognised source file (by extension) an `@spec` counts only
/// inside a comment: after the line's first comment opener that is not
/// inside a string literal or block comment. `s = "# @spec A-1"` cites
/// nothing; `x = 1  # @spec A-1` cites `A-1`. Markdown, YAML and unknown
/// extensions keep the keyword-only rule ([`find_citations_in_line`]). A
/// `.json` file has no comments: the result is always empty.
#[must_use]
pub fn find_citation_lists_in_source_text(path: &Path, text: &str) -> Vec<(usize, CitationList)> {
    if is_json(path) {
        return Vec::new();
    }
    let syntax = comment_syntax_for(path);
    let mut carry = Carry::Code;
    text.lines()
        .enumerate()
        .flat_map(|(line, l)| {
            citation_lists_carried(l, syntax, &mut carry)
                .into_iter()
                .map(move |list| (line, list))
        })
        .collect()
}

/// [`find_citations_in_line`] for a line of the file at `path`, with the
/// comment rule of [`find_citation_lists_in_source_line`].
#[cfg(test)]
fn find_citations_in_source_line(path: &Path, line: &str) -> Vec<LineCitation> {
    find_citation_lists_in_source_line(path, line)
        .into_iter()
        .flat_map(|l| l.ids)
        .collect()
}

#[cfg(test)]
fn citation_lists_with(line: &str, syntax: Option<&CommentSyntax>) -> Vec<CitationList> {
    citation_lists_carried(line, syntax, &mut line_local_carry(line, syntax))
}

/// A line read on its own has no preceding `/*`; a leading `*` (not `*/`)
/// stands in for one. Whole-text scans track `/*` instead, so a code line
/// such as `*s = "..."` is not mistaken for a comment there.
#[cfg(test)]
fn line_local_carry(line: &str, syntax: Option<&CommentSyntax>) -> Carry {
    let t = line.trim_start();
    if syntax.is_some_and(|s| s.block_comments) && t.starts_with('*') && !t.starts_with("*/") {
        Carry::Block
    } else {
        Carry::Code
    }
}

/// [`citation_lists_with`] for a line that starts in state `carry`, leaving
/// in `carry` the state the line ends in.
fn citation_lists_carried(
    line: &str,
    syntax: Option<&CommentSyntax>,
    carry: &mut Carry,
) -> Vec<CitationList> {
    let Some(syntax) = syntax else {
        return find_citation_lists_in_line(line);
    };
    // The state must advance on every line, cited or not.
    let parts = comment_start_carried(line, syntax, carry);
    let lists = find_citation_lists_in_line(line);
    if lists.is_empty() {
        return lists;
    }
    let segments = comment_segments(line, parts);
    let spans: Vec<std::ops::Range<usize>> = segments
        .iter()
        .flat_map(|seg| {
            code_spans(&line[seg.clone()])
                .into_iter()
                .map(move |r| r.start + seg.start..r.end + seg.start)
        })
        .collect();
    lists
        .into_iter()
        .filter(|l| segments.iter().any(|s| s.contains(&l.keyword.start)))
        // Prose about the syntax, as in a doc comment that says
        // "write `@spec AUTH-001`", is an example, not a citation.
        .filter(|l| !spans.iter().any(|r| r.contains(&l.keyword.start)))
        .collect()
}

/// The byte ranges of `line` that are comment, from its [`CommentParts`].
fn comment_segments(line: &str, parts: CommentParts) -> Vec<std::ops::Range<usize>> {
    (parts.lead > 0)
        .then_some(0..parts.lead)
        .into_iter()
        .chain(parts.blocks)
        .chain(parts.tail.map(|t| t..line.len()))
        .collect()
}

/// Byte ranges inside `text` covered by closed Markdown code spans: a run
/// of backticks up to the next run of the same length. An unclosed run
/// opens nothing.
fn code_spans(text: &str) -> Vec<std::ops::Range<usize>> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'`' {
            i += 1;
            continue;
        }
        let open = bytes[i..].iter().take_while(|&&b| b == b'`').count();
        let body = i + open;
        let mut j = body;
        let mut closed = None;
        while j < bytes.len() {
            if bytes[j] == b'`' {
                let run = bytes[j..].iter().take_while(|&&b| b == b'`').count();
                if run == open {
                    closed = Some(j);
                    break;
                }
                j += run;
            } else {
                j += 1;
            }
        }
        match closed {
            Some(end) => {
                spans.push(body..end);
                i = end + open;
            }
            None => i = body,
        }
    }
    spans
}

/// How a single quote behaves in a language family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SingleQuote {
    /// `'…'` is a string, as `"…"` is.
    String,
    /// `'` starts a char literal (`'x'`, `'\n'`) only when one closes
    /// right after; otherwise it is a lifetime or label (`'a`).
    CharLiteral,
    /// Only `"` delimits a string: `'` and `` ` `` are Clojure's quote and
    /// syntax-quote forms (`'foo`, `` `(do ~x) ``).
    Plain,
}

/// The raw string forms of a language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RawStrings {
    None,
    /// `r"…"`, `r#"…"#`, `br#"…"#`, `cr#"…"#`: closed only by a `"` followed
    /// by as many `#` as opened them.
    Rust,
    /// C# `@"…"`, `$@"…"`, `@$"…"`: closed by a `"` that is not doubled.
    Verbatim,
    /// C++ `R"delim(…)delim"`, with an optional `u8`, `u`, `U` or `L` prefix.
    Cpp,
}

/// What closes a raw string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RawClose {
    /// A `"` followed by this many `#`.
    Hashes(usize),
    /// A `"` that is not doubled.
    Verbatim,
    /// `)`, the first `len` bytes of the delimiter (at most 16), then `"`.
    Delimiter([u8; 16], usize),
}

/// The comment and string syntax a line is scanned with.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)] // independent per-language traits, in static tables
struct CommentSyntax {
    line_openers: &'static [&'static str],
    /// `/*` opens a comment, and a line whose first non-blank character
    /// is `*` (not `*/`) continues one.
    block_comments: bool,
    single_quote: SingleQuote,
    /// Which raw strings (no escapes, and free to span lines) the language has.
    raw_strings: RawStrings,
    /// `"""` (and `'''` where `'` delimits strings) opens a string that
    /// only the same triple closes: Python, Kotlin, Scala, Swift, Java, Groovy.
    triple_quotes: bool,
    /// The quotes whose strings may span lines: one left open at the end of
    /// a line continues on the next. Elsewhere a string ends with its line,
    /// so a lone quote in a JavaScript regex (`/"/`) hides nothing after it.
    multi_line: &'static [u8],
    /// A `"""` that starts its line opens a docstring, whose lines are
    /// read one at a time as before: a `#` line in it cites.
    docstrings: bool,
    /// `` `…` `` strings hold `${…}` interpolations, which may contain
    /// quotes and nested templates.
    templates: bool,
    /// The byte that escapes the next one inside a string: `\\` in most
    /// languages, `` ` `` in PowerShell, none in SQL.
    escape: Option<u8>,
    /// Whether [`Self::escape`] works inside `'…'` too; shell and
    /// PowerShell single-quoted strings are literal.
    single_quote_escapes: bool,
    /// Whether [`Self::escape`] also escapes the next byte outside strings,
    /// as in shell (`\"`) and PowerShell (`` `" ``).
    code_escapes: bool,
}

impl CommentSyntax {
    /// The escape byte inside a string delimited by `q`.
    fn escape_in(&self, q: u8) -> Option<u8> {
        if q == b'\'' && !self.single_quote_escapes {
            None
        } else {
            self.escape
        }
    }
}

static C_LIKE: CommentSyntax = CommentSyntax {
    line_openers: &["//"],
    block_comments: true,
    single_quote: SingleQuote::CharLiteral,
    raw_strings: RawStrings::None,
    triple_quotes: true,
    multi_line: b"",
    docstrings: false,
    templates: false,
    escape: Some(b'\\'),
    single_quote_escapes: true,
    code_escapes: false,
};

static GO: CommentSyntax = CommentSyntax {
    multi_line: b"`",
    ..C_LIKE
};

static CSHARP: CommentSyntax = CommentSyntax {
    raw_strings: RawStrings::Verbatim,
    ..C_LIKE
};

static CPP: CommentSyntax = CommentSyntax {
    raw_strings: RawStrings::Cpp,
    ..C_LIKE
};

static RUST: CommentSyntax = CommentSyntax {
    line_openers: &["//"],
    block_comments: true,
    single_quote: SingleQuote::CharLiteral,
    raw_strings: RawStrings::Rust,
    triple_quotes: false,
    multi_line: b"\"",
    docstrings: false,
    templates: false,
    escape: Some(b'\\'),
    single_quote_escapes: true,
    code_escapes: false,
};

static JS_LIKE: CommentSyntax = CommentSyntax {
    line_openers: &["//"],
    block_comments: true,
    single_quote: SingleQuote::String,
    raw_strings: RawStrings::None,
    triple_quotes: true,
    multi_line: b"`",
    docstrings: false,
    templates: true,
    escape: Some(b'\\'),
    single_quote_escapes: true,
    code_escapes: false,
};

static HASH: CommentSyntax = CommentSyntax {
    line_openers: &["#"],
    block_comments: false,
    single_quote: SingleQuote::String,
    raw_strings: RawStrings::None,
    triple_quotes: true,
    multi_line: b"\"",
    docstrings: true,
    templates: false,
    escape: Some(b'\\'),
    single_quote_escapes: true,
    code_escapes: false,
};

static SHELL: CommentSyntax = CommentSyntax {
    single_quote_escapes: false,
    code_escapes: true,
    ..HASH
};

static POWERSHELL: CommentSyntax = CommentSyntax {
    escape: Some(b'`'),
    ..SHELL
};

static ZIG: CommentSyntax = CommentSyntax {
    line_openers: &["//"],
    block_comments: false,
    single_quote: SingleQuote::CharLiteral,
    raw_strings: RawStrings::None,
    triple_quotes: false,
    multi_line: b"",
    docstrings: false,
    templates: false,
    escape: Some(b'\\'),
    single_quote_escapes: true,
    code_escapes: false,
};

static PHP: CommentSyntax = CommentSyntax {
    line_openers: &["//", "#"],
    block_comments: true,
    single_quote: SingleQuote::String,
    raw_strings: RawStrings::None,
    triple_quotes: false,
    multi_line: b"\"",
    docstrings: false,
    templates: false,
    escape: Some(b'\\'),
    single_quote_escapes: true,
    code_escapes: false,
};

static HCL: CommentSyntax = CommentSyntax {
    line_openers: &["#", "//"],
    block_comments: true,
    single_quote: SingleQuote::String,
    raw_strings: RawStrings::None,
    triple_quotes: false,
    multi_line: b"",
    docstrings: false,
    templates: false,
    escape: Some(b'\\'),
    single_quote_escapes: true,
    code_escapes: false,
};

static SQL: CommentSyntax = CommentSyntax {
    line_openers: &["--"],
    block_comments: true,
    single_quote: SingleQuote::String,
    raw_strings: RawStrings::None,
    triple_quotes: false,
    multi_line: b"",
    docstrings: false,
    templates: false,
    escape: None,
    single_quote_escapes: false,
    code_escapes: false,
};

static LUA: CommentSyntax = CommentSyntax {
    line_openers: &["--"],
    block_comments: false,
    single_quote: SingleQuote::String,
    raw_strings: RawStrings::None,
    triple_quotes: false,
    multi_line: b"",
    docstrings: false,
    templates: false,
    escape: Some(b'\\'),
    single_quote_escapes: true,
    code_escapes: false,
};

/// `'` as char literal keeps primes (`x'`) from opening a string.
static HASKELL: CommentSyntax = CommentSyntax {
    line_openers: &["--"],
    block_comments: false,
    single_quote: SingleQuote::CharLiteral,
    raw_strings: RawStrings::None,
    triple_quotes: false,
    multi_line: b"",
    docstrings: false,
    templates: false,
    escape: Some(b'\\'),
    single_quote_escapes: true,
    code_escapes: false,
};

static LISP: CommentSyntax = CommentSyntax {
    line_openers: &[";"],
    block_comments: false,
    single_quote: SingleQuote::Plain,
    raw_strings: RawStrings::None,
    triple_quotes: false,
    multi_line: b"\"",
    docstrings: false,
    templates: false,
    escape: Some(b'\\'),
    single_quote_escapes: true,
    // `\"` is a character literal.
    code_escapes: true,
};

/// Every extension [`comment_syntax_for`] knows, in its order: the files
/// counted as code, for front ends that watch or open them. A test checks
/// the two agree.
pub const CODE_EXTENSIONS: &[&str] = &[
    "rs", "go", "java", "scala", "sc", "sbt", "kt", "kts", "swift", "cs", "cpp", "c", "h", "hpp",
    "ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts", "proto", "dart", "groovy", "gradle",
    "py", "rb", "sh", "bash", "zsh", "fish", "ps1", "ex", "exs", "zig", "php", "tf", "hcl", "sql",
    "lua", "hs", "clj", "cljs", "cljc",
];

/// Comment syntax by extension. This table is also the list of code
/// extensions: [`classify_path`] treats a file as code exactly when it has
/// a row here. `None` means the keyword-only rule applies. Block forms
/// other than `/* */` (`--[[ ]]`, `{- -}`, `<# #>`) are not modelled.
fn comment_syntax_for(path: &Path) -> Option<&'static CommentSyntax> {
    match path.extension().and_then(|e| e.to_str())? {
        "rs" => Some(&RUST),
        "go" => Some(&GO),
        "java" | "scala" | "sc" | "sbt" | "kt" | "kts" | "swift" => Some(&C_LIKE),
        "cs" => Some(&CSHARP),
        "cpp" | "c" | "h" | "hpp" => Some(&CPP),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" | "proto" | "dart"
        | "groovy" | "gradle" => Some(&JS_LIKE),
        // fish keeps `\` escapes inside `'…'`, as the Python rules do.
        "py" | "rb" | "fish" | "ex" | "exs" => Some(&HASH),
        "sh" | "bash" | "zsh" => Some(&SHELL),
        "ps1" => Some(&POWERSHELL),
        "zig" => Some(&ZIG),
        "php" => Some(&PHP),
        "tf" | "hcl" => Some(&HCL),
        "sql" => Some(&SQL),
        "lua" => Some(&LUA),
        "hs" => Some(&HASKELL),
        "clj" | "cljs" | "cljc" => Some(&LISP),
        _ => None,
    }
}

/// What a line leaves open for the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Carry {
    #[default]
    Code,
    /// Inside a string of a quote in [`CommentSyntax::multi_line`].
    Quote(u8),
    /// Inside a JavaScript template literal, at this nesting.
    Template(TemplateNest),
    /// Inside a `"""` or `'''` string.
    Triple(u8),
    /// Inside a docstring opened by this triple quote.
    Docstring(u8),
    /// Inside a raw string that this closes.
    Raw(RawClose),
    /// Inside a `/* */` comment.
    Block,
}

/// The comment on a line: bytes `..lead`, the rest of a block comment
/// carried in from earlier lines, the `/* */` comments in `blocks` that
/// close on the line, and everything from `tail` on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct CommentParts {
    lead: usize,
    blocks: Vec<std::ops::Range<usize>>,
    tail: Option<usize>,
}

impl CommentParts {
    fn scan(bytes: &[u8], from: usize, syntax: &CommentSyntax, carry: &mut Carry) -> Self {
        let mut blocks = Vec::new();
        let tail = scan_code(bytes, from, syntax, carry, &mut blocks);
        Self {
            lead: 0,
            blocks,
            tail,
        }
    }
}

/// Byte offset where the comment on `line` starts, if it has one: the
/// first opener outside a string literal. A string still open at the end
/// of the line swallows the rest of it.
#[cfg(test)]
fn comment_start(line: &str, syntax: &CommentSyntax) -> Option<usize> {
    let parts = comment_start_carried(line, syntax, &mut line_local_carry(line, Some(syntax)));
    parts.blocks.first().map(|b| b.start).or(parts.tail)
}

/// The comment parts of a line that starts in state `carry`, leaving in
/// `carry` the state the line ends in.
fn comment_start_carried(line: &str, syntax: &CommentSyntax, carry: &mut Carry) -> CommentParts {
    let bytes = line.as_bytes();
    let closed = match *carry {
        Carry::Code => Some(0),
        Carry::Block => {
            let Some(k) = find(bytes, 0, b"*/") else {
                return CommentParts {
                    tail: Some(0),
                    ..CommentParts::default()
                };
            };
            *carry = Carry::Code;
            return CommentParts {
                lead: k + 2,
                ..CommentParts::scan(bytes, k + 2, syntax, carry)
            };
        }
        Carry::Template(mut nest) => {
            let end = template_scan(bytes, 0, &mut nest);
            *carry = Carry::Template(nest);
            end
        }
        Carry::Quote(q) => string_end(bytes, 0, q, syntax.escape_in(q)),
        Carry::Docstring(q) => match find(bytes, 0, &[q, q, q]) {
            Some(k) => Some(k + 3),
            // A docstring line is read on its own, as it always was.
            None => return CommentParts::scan(bytes, 0, syntax, &mut Carry::Code),
        },
        Carry::Triple(q) => find(bytes, 0, &[q, q, q]).map(|k| k + 3),
        Carry::Raw(close) => raw_string_close(bytes, 0, close),
    };
    let Some(from) = closed else {
        return CommentParts::default();
    };
    *carry = Carry::Code;
    CommentParts::scan(bytes, from, syntax, carry)
}

/// The comment opener in `bytes[from..]`, outside strings, that runs to
/// the end of the line, pushing each `/* */` that closes before it onto
/// `blocks` and setting `carry` to what is still open at the end.
fn scan_code(
    bytes: &[u8],
    from: usize,
    syntax: &CommentSyntax,
    carry: &mut Carry,
    blocks: &mut Vec<std::ops::Range<usize>>,
) -> Option<usize> {
    let mut i = from;
    while i < bytes.len() {
        let b = bytes[i];
        // Byte-wise: `i` may sit inside a multi-byte character here.
        if syntax.code_escapes && Some(b) == syntax.escape {
            i += 2;
            continue;
        }
        let rest = &bytes[i..];
        if syntax
            .line_openers
            .iter()
            .any(|o| rest.starts_with(o.as_bytes()))
        {
            return Some(i);
        }
        if syntax.block_comments && rest.starts_with(b"/*") {
            let Some(k) = find(bytes, i + 2, b"*/") else {
                *carry = Carry::Block;
                return Some(i);
            };
            blocks.push(i..k + 2);
            i = k + 2;
            continue;
        }
        if let Some((body, close)) = raw_string_open(bytes, i, syntax.raw_strings) {
            let Some(end) = raw_string_close(bytes, body, close) else {
                *carry = Carry::Raw(close);
                return None;
            };
            i = end;
            continue;
        }
        if syntax.templates
            && b == b'/'
            && regex_can_start(&bytes[..i])
            && let Some(end) = regex_end(bytes, i + 1)
        {
            i = end;
            continue;
        }
        let triple = |q: u8| syntax.triple_quotes && rest.starts_with(&[q, q, q]);
        match b {
            b'"' | b'\''
                if triple(b) && (b == b'"' || syntax.single_quote == SingleQuote::String) =>
            {
                let Some(k) = find(bytes, i + 3, &[b, b, b]) else {
                    *carry = if syntax.docstrings && starts_docstring(&bytes[..i]) {
                        Carry::Docstring(b)
                    } else {
                        Carry::Triple(b)
                    };
                    return None;
                };
                i = k + 3;
                continue;
            }
            b'"' => {}
            b'`' if syntax.single_quote != SingleQuote::Plain => {}
            b'\'' => match syntax.single_quote {
                SingleQuote::String => {}
                SingleQuote::Plain => {
                    i += 1;
                    continue;
                }
                SingleQuote::CharLiteral => {
                    // `'` is ASCII, so `i` is a character boundary.
                    if let Some(len) = std::str::from_utf8(&bytes[i..])
                        .ok()
                        .and_then(char_literal_len)
                    {
                        i += len;
                    } else {
                        i += 1;
                    }
                    continue;
                }
            },
            _ => {
                i += 1;
                continue;
            }
        }
        if b == b'`' && syntax.templates {
            let mut nest = TemplateNest::default();
            let Some(end) = template_scan(bytes, i + 1, &mut nest) else {
                *carry = Carry::Template(nest);
                return None;
            };
            i = end;
            continue;
        }
        let Some(end) = string_end(bytes, i + 1, b, syntax.escape_in(b)) else {
            if syntax.multi_line.contains(&b) {
                *carry = Carry::Quote(b);
            }
            return None;
        };
        i = end;
    }
    None
}

/// Whether a triple quote after `before` opens a Python docstring: it starts
/// its line, after at most a two-letter string prefix (`r`, `u`, `rb`, …).
fn starts_docstring(before: &[u8]) -> bool {
    let letters = before
        .iter()
        .rev()
        .take_while(|b| b"rRuUbBfF".contains(b))
        .count();
    letters <= 2
        && before[..before.len() - letters]
            .iter()
            .all(u8::is_ascii_whitespace)
}

/// The index just past the unescaped `q` that closes a string whose body
/// starts at `from`, if the line has one.
fn string_end(bytes: &[u8], from: usize, q: u8, escape: Option<u8>) -> Option<usize> {
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            b if Some(b) == escape => i += 2,
            b if b == q => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// Whether a `/` after `before` starts a JavaScript regex literal rather
/// than a division: it does where an expression can start.
fn regex_can_start(before: &[u8]) -> bool {
    let trimmed = before.trim_ascii_end();
    let Some(&last) = trimmed.last() else {
        return true;
    };
    // Not `<` or `>`: a JSX closing tag (`<b>x</b>`) is far more common
    // than a comparison with a regex.
    if b"(,=:[!&|?{};+-*%~^".contains(&last) {
        return true;
    }
    let word_start = trimmed
        .iter()
        .rposition(|b| !(b.is_ascii_alphanumeric() || *b == b'_' || *b == b'$'))
        .map_or(0, |k| k + 1);
    matches!(
        &trimmed[word_start..],
        b"return" | b"typeof" | b"case" | b"do" | b"else" | b"in" | b"of" | b"void" | b"yield"
    )
}

/// The index just past a regex literal whose body starts at `from` (and its
/// flags), or `None` when it does not close on the line.
fn regex_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    let mut in_class = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'[' => in_class = true,
            b']' => in_class = false,
            b'/' if !in_class => {
                let flags = bytes[i + 1..]
                    .iter()
                    .take_while(|b| b.is_ascii_alphabetic())
                    .count();
                return Some(i + 1 + flags);
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// How deep a line inside a template literal is: the brace depth of each
/// `${` open around it, outermost first, and whether it is in template text
/// rather than in the innermost `${…}` expression. In text, `len` `${`
/// separate it from the outermost template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TemplateNest {
    depths: [u8; 8],
    len: usize,
    in_text: bool,
}

impl Default for TemplateNest {
    fn default() -> Self {
        Self {
            depths: [0; 8],
            len: 0,
            in_text: true,
        }
    }
}

/// The index just past the `` ` `` that closes the outermost template
/// literal, scanning from `from` at `nest`, or `None` when the line ends
/// inside it, leaving in `nest` where.
fn template_scan(bytes: &[u8], from: usize, nest: &mut TemplateNest) -> Option<usize> {
    let mut i = from;
    while i < bytes.len() {
        let b = bytes[i];
        if nest.in_text {
            match b {
                b'\\' => i += 1,
                b'`' if nest.len == 0 => return Some(i + 1),
                b'`' => nest.in_text = false,
                // Nesting deeper than `depths` holds stays in text.
                b'$' if bytes.get(i + 1) == Some(&b'{') && nest.len < nest.depths.len() => {
                    nest.depths[nest.len] = 1;
                    nest.len += 1;
                    nest.in_text = false;
                    i += 1;
                }
                _ => {}
            }
            i += 1;
            continue;
        }
        let depth = &mut nest.depths[nest.len - 1];
        match b {
            b'{' => *depth = depth.saturating_add(1),
            b'}' => {
                *depth -= 1;
                if *depth == 0 {
                    nest.len -= 1;
                    nest.in_text = true;
                }
            }
            q @ (b'"' | b'\'') => {
                // A `"…"` or `'…'` string ends with its line.
                i = string_end(bytes, i + 1, q, Some(b'\\'))?;
                continue;
            }
            b'`' => nest.in_text = true,
            _ => {}
        }
        i += 1;
    }
    None
}

fn find(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|k| from + k)
}

/// Where the body of the raw string starting at `i` begins, and what
/// closes it. `None` when no raw string of the `kind` starts there,
/// including when the prefix ends an identifier (`for"`, `FOOR"`).
fn raw_string_open(bytes: &[u8], i: usize, kind: RawStrings) -> Option<(usize, RawClose)> {
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    if kind == RawStrings::None || (i > 0 && ident(bytes[i - 1])) {
        return None;
    }
    let rest = &bytes[i..];
    match kind {
        RawStrings::None => None,
        RawStrings::Rust => {
            let mut j = i;
            if matches!(bytes.get(j), Some(b'b' | b'c')) {
                j += 1;
            }
            if bytes.get(j) != Some(&b'r') {
                return None;
            }
            j += 1;
            let hashes = bytes[j..].iter().take_while(|&&b| b == b'#').count();
            j += hashes;
            if bytes.get(j) != Some(&b'"') {
                return None;
            }
            Some((j + 1, RawClose::Hashes(hashes)))
        }
        RawStrings::Verbatim => [&b"@\""[..], b"$@\"", b"@$\""]
            .iter()
            .find(|p| rest.starts_with(p))
            .map(|p| (i + p.len(), RawClose::Verbatim)),
        RawStrings::Cpp => {
            let prefix = [&b"u8R\""[..], b"uR\"", b"UR\"", b"LR\"", b"R\""]
                .iter()
                .find(|p| rest.starts_with(p))?
                .len();
            let open = i + prefix;
            let len = bytes[open..].iter().take(17).position(|&b| b == b'(')?;
            let delim = &bytes[open..open + len];
            if delim
                .iter()
                .any(|&b| b.is_ascii_whitespace() || matches!(b, b')' | b'\\' | b'"'))
            {
                return None;
            }
            let mut stored = [0u8; 16];
            stored[..len].copy_from_slice(delim);
            Some((open + len + 1, RawClose::Delimiter(stored, len)))
        }
    }
}

/// The index just past what `close` looks for in a raw string whose body
/// starts at `from`, if the line has it.
fn raw_string_close(bytes: &[u8], from: usize, close: RawClose) -> Option<usize> {
    match close {
        RawClose::Hashes(hashes) => (from..bytes.len()).find_map(|j| {
            let closes = bytes[j] == b'"'
                && bytes
                    .get(j + 1..j + 1 + hashes)
                    .is_some_and(|h| h.iter().all(|&b| b == b'#'));
            closes.then_some(j + 1 + hashes)
        }),
        RawClose::Verbatim => {
            let mut j = from;
            while j < bytes.len() {
                if bytes[j] == b'"' {
                    if bytes.get(j + 1) != Some(&b'"') {
                        return Some(j + 1);
                    }
                    j += 1;
                }
                j += 1;
            }
            None
        }
        RawClose::Delimiter(stored, len) => {
            let mut needle = Vec::with_capacity(len + 2);
            needle.push(b')');
            needle.extend_from_slice(&stored[..len]);
            needle.push(b'"');
            find(bytes, from, &needle).map(|k| k + needle.len())
        }
    }
}

/// Length in bytes of the char literal `rest` starts with (`'x'`,
/// `'\n'`, `'\u{1F600}'`), or `None` when the `'` is a lifetime or label.
fn char_literal_len(rest: &str) -> Option<usize> {
    let body = rest.strip_prefix('\'')?;
    if let Some(escaped) = body.strip_prefix('\\') {
        // The escaped character itself may be a quote (`'\''`), so the
        // closing quote is searched for after it.
        let first = escaped.chars().next()?;
        let after = &escaped[first.len_utf8()..];
        let close = after.char_indices().take(10).find(|&(_, c)| c == '\'')?.0;
        return Some(2 + first.len_utf8() + close + 1);
    }
    let c = body.chars().next()?;
    body[c.len_utf8()..]
        .starts_with('\'')
        .then(|| 1 + c.len_utf8() + 1)
}

/// Heuristic classification of a path into a [`CitationKind`].
///
/// `path` must be relative to the repo root: every component counts, so
/// directories above the root would change the result.
///
/// Markdown / YAML extensions are documentation regardless of where the
/// file lives — a `.md` file under `tests/fixtures/` is still prose,
/// not a test. That lets the doc tree contain `@spec` examples without
/// the source scanner mistaking them for actual citations from tests.
/// The one exception is YAML under an `evals` directory, where eval cases
/// are commonly written as YAML.
///
/// Otherwise, paths whose components include `tests`, `test` or `evals`
/// (or whose filename matches `*_test.go` / `*.test.ts` / `test_*.py`
/// conventions) classify as Test; extensions with a known comment syntax
/// ([`comment_syntax_for`]) classify as Code; anything else classifies as
/// Other.
fn classify_path(path: &Path) -> CitationKind {
    let ext = path.extension().and_then(|e| e.to_str());

    // Documentation extensions never count as Code, and count as Test only
    // as YAML eval cases.
    if matches!(ext, Some("md" | "yaml" | "yml")) {
        if path_has_component(path, "specs") && path_has_component(path, "docs") {
            return CitationKind::Spec;
        }
        if ext != Some("md") && path_has_component(path, "evals") {
            return CitationKind::Test;
        }
        return CitationKind::Other;
    }

    if path_has_component(path, "tests")
        || path_has_component(path, "test")
        || path_has_component(path, "evals")
        || is_test_filename(path)
    {
        return CitationKind::Test;
    }

    if comment_syntax_for(path).is_some() {
        CitationKind::Code
    } else {
        CitationKind::Other
    }
}

fn path_has_component(path: &Path, target: &str) -> bool {
    path.components().any(|c| match c {
        std::path::Component::Normal(s) => s == target,
        _ => false,
    })
}

fn is_test_filename(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    name.contains(".test.")
        || name.contains(".spec.")
        || name.contains("_test.")
        || name.ends_with("_test.go")
        || name.starts_with("test_")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn lists(line: &str) -> Vec<(&str, Vec<&str>)> {
        find_citation_lists_in_line(line)
            .into_iter()
            .map(|l| {
                (
                    &line[l.keyword],
                    l.ids.iter().map(|c| &line[c.byte_range.clone()]).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn citation_lists_carry_the_keyword_and_every_id() {
        assert_eq!(
            lists("// @spec AUTH-001, AUTH-002"),
            vec![("@spec", vec!["AUTH-001", "AUTH-002"])]
        );
        assert_eq!(
            lists("// @spec AUTH-001 AUTH-002"),
            vec![("@spec", vec!["AUTH-001", "AUTH-002"])]
        );
        assert_eq!(
            lists("// @spec AUTH-001 — uses SHA-256"),
            vec![("@spec", vec!["AUTH-001"])]
        );
        let kw = &find_citation_lists_in_line("// é @spec A-1")[0].keyword;
        assert_eq!(*kw, 6..11);
    }

    #[test]
    fn each_spec_keyword_starts_its_own_list() {
        assert_eq!(
            lists("// @spec A-1 and @spec B-2, B-3"),
            vec![("@spec", vec!["A-1"]), ("@spec", vec!["B-2", "B-3"])]
        );
        assert_eq!(lists("// @specification A-001"), vec![]);
        assert_eq!(lists("no citation here"), vec![]);
    }

    #[test]
    fn citations_in_line_flatten_the_lists() {
        let line = "// @spec A-1 x @spec B-2, B-3";
        let flat: Vec<_> = find_citation_lists_in_line(line)
            .into_iter()
            .flat_map(|l| l.ids)
            .collect();
        assert_eq!(find_citations_in_line(line), flat);
        assert_eq!(flat.len(), 3);
    }

    fn scan(content: &str, path: &str) -> Vec<SpecCitation> {
        let mut out = Vec::new();
        scan_content(content, Path::new(path), &mut out);
        out
    }

    #[test]
    fn scan_content_classifies_the_path_it_is_given() {
        let kinds = |path| scan("// @spec A-001\n", path)[0].kind;
        assert_eq!(kinds("tests/x.rs"), CitationKind::Test);
        assert_eq!(kinds("src/x.rs"), CitationKind::Code);
        assert_eq!(
            scan("// @spec A-001\n", "src/x.rs")[0].file,
            Path::new("src/x.rs")
        );
    }

    #[test]
    fn finds_single_citation() {
        let out = scan("// @spec AUTH-001\nfn login() {}\n", "src/auth.rs");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id.as_str(), "AUTH-001");
        assert_eq!(out[0].line, 1);
    }

    #[test]
    fn finds_multiple_citations_on_one_line() {
        let out = scan(
            "// @spec AUTH-001, AUTH-002, AUTH-003\nfn login() {}\n",
            "src/auth.rs",
        );
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].id.as_str(), "AUTH-001");
        assert_eq!(out[1].id.as_str(), "AUTH-002");
        assert_eq!(out[2].id.as_str(), "AUTH-003");
    }

    #[test]
    fn captures_correct_line_numbers() {
        let content =
            "fn one() {}\n// @spec AUTH-001\nfn two() {}\n\n// @spec AUTH-002\nfn three() {}\n";
        let out = scan(content, "src/auth.rs");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].line, 2);
        assert_eq!(out[1].line, 5);
    }

    #[test]
    fn ignores_lines_without_at_spec_keyword() {
        // AUTH-001 appears but no `@spec` marker — should not be captured.
        let out = scan("const SPEC_NAMES = ['AUTH-001'];\n", "src/x.ts");
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn ignores_at_specification_pseudo_keyword() {
        // `@specification` should not trigger because of the `\b` after `@spec`.
        let out = scan("// @specification of AUTH-001 follows\n", "src/x.ts");
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn ignores_no_digit_pseudo_id() {
        // `A-Z` matches the shape regex but has no digit — must be skipped.
        let out = scan("// @spec A-Z\nfn x() {}\n", "src/x.rs");
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn ignores_mid_camelcase_hits() {
        // Without `\b…\b` we'd match `GSI-By` inside `GSI-ByReminderDue`.
        let out = scan("// @spec AUTH-001 see also GSI-ByReminderDue\n", "src/x.ts");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id.as_str(), "AUTH-001");
    }

    #[test]
    fn classifies_code_paths() {
        let out = scan("// @spec AUTH-001\n", "src/auth/login.ts");
        assert_eq!(out[0].kind, CitationKind::Code);
    }

    #[test]
    fn classifies_test_paths_via_directory() {
        let out = scan("// @spec AUTH-001\n", "tests/auth/login.ts");
        assert_eq!(out[0].kind, CitationKind::Test);
    }

    #[test]
    fn classifies_test_paths_via_filename_convention() {
        for path in [
            "src/auth/login.test.ts",
            "src/auth/login.spec.ts",
            "internal/auth/login_test.go",
            "auth/test_login.py",
        ] {
            let comment = if Path::new(path).extension() == Some("py".as_ref()) {
                "#"
            } else {
                "//"
            };
            let out = scan(&format!("{comment} @spec AUTH-001\n"), path);
            assert_eq!(out[0].kind, CitationKind::Test, "path: {path}");
        }
    }

    /// The IDs `scan_content` finds in `content` at `path`.
    fn source_ids(content: &str, path: &str) -> Vec<String> {
        scan(content, path)
            .into_iter()
            .map(|c| c.id.as_str().to_string())
            .collect()
    }

    #[test]
    fn a_code_line_starting_with_star_is_not_a_comment_line() {
        for content in [
            "fn f(s: &mut String) {\n    *s = \"@spec A-001\".to_string();\n}\n",
            "    *s = r#\"\nlet x = 1; // @spec A-001\n\"#;\n",
            "let s = r#\"\n* @spec A-001\n\"#;\n",
        ] {
            assert_eq!(
                source_ids(content, "src/x.rs"),
                Vec::<String>::new(),
                "{content}"
            );
        }
    }

    #[test]
    fn string_literal_mentions_in_code_are_not_citations() {
        for (content, path) in [
            (r##"s = "# @spec A-001""##, "tests/x.py"),
            (r#"let s = "// @spec A-001";"#, "tests/x.rs"),
            ("const s = '// @spec A-001';", "x.test.ts"),
            ("const s = `// @spec A-001`;", "x.ts"),
            (r#"#[test] fn f() { let s = "@spec A-001"; }"#, "src/x.rs"),
            (r#"let x = a * b; s = "@spec A-001""#, "src/x.rs"),
            (r#"let s = "abc \" // @spec A-001";"#, "src/x.rs"),
            (r#"x = "unterminated // @spec A-001"#, "src/x.go"),
            ("let s = @spec A-001;", "src/x.rs"),
            ("// floor x = a // b; @spec A-001", "src/x.py"),
        ] {
            assert_eq!(
                source_ids(content, path),
                Vec::<String>::new(),
                "{path}: {content}"
            );
        }
    }

    #[test]
    fn citations_in_comments_still_count() {
        for (content, path) in [
            ("fn x() {} // @spec A-001", "src/x.rs"),
            ("x = 1  # @spec A-001", "src/x.py"),
            (r#"let u = "http://x"; // @spec A-001"#, "src/x.rs"),
            ("fn f<'a>(x: &'a str) {} // @spec A-001", "src/x.rs"),
            ("fn f(x: &'static str) {} // @spec A-001", "src/x.rs"),
            ("break 'outer; // @spec A-001", "src/x.rs"),
            (r#"let c = '"'; // @spec A-001"#, "src/x.rs"),
            (r"let c = '\''; // @spec A-001", "src/x.rs"),
            ("let c = 'é'; // @spec A-001", "src/x.rs"),
            ("/*\n * @spec A-001\n */", "src/x.rs"),
            ("/* @spec A-001 */", "src/x.rs"),
            ("  /** @spec A-001 */", "src/x.ts"),
            ("/// @spec A-001", "src/x.rs"),
            ("# @spec A-001", "spec/x_spec.rb"),
            (r"puts 'it''s' # @spec A-001", "lib/x.rb"),
            ("let é = 1; // @spec A-001", "src/x.rs"),
        ] {
            assert_eq!(
                source_ids(content, path),
                vec!["A-001"],
                "{path}: {content}"
            );
        }
    }

    #[test]
    fn only_the_citation_in_the_comment_counts() {
        assert_eq!(
            source_ids(r##"s = "# @spec A-001"  # @spec B-002"##, "tests/x.py"),
            vec!["B-002"]
        );
        assert_eq!(
            source_ids(
                r#"let s = "@spec A-001"; // @spec B-002, B-003"#,
                "src/x.rs"
            ),
            vec!["B-002", "B-003"]
        );
    }

    #[test]
    fn a_hash_is_not_a_comment_in_c_like_files_nor_slashes_in_python() {
        assert_eq!(
            source_ids("#[cfg(test)] // @spec A-001", "src/x.rs"),
            vec!["A-001"]
        );
        assert_eq!(
            source_ids(r#"x = a // b; s = "@spec A-001""#, "src/x.py"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn prose_and_unknown_files_keep_the_keyword_only_rule() {
        assert_eq!(
            source_ids("- @spec AUTH-001\n", "docs/specs/a-specs.md"),
            vec!["AUTH-001"]
        );
        assert_eq!(
            source_ids("See @spec AUTH-001\n", "docs/notes.md"),
            vec!["AUTH-001"]
        );
        assert_eq!(
            source_ids("note: @spec AUTH-001\n", "config/x.yaml"),
            vec!["AUTH-001"]
        );
        assert_eq!(
            source_ids(r#"s = "@spec AUTH-001""#, "x.unknownext"),
            vec!["AUTH-001"]
        );
    }

    #[test]
    fn source_line_finders_report_whole_line_byte_ranges() {
        let line = r#"let s = "@spec A-001"; // @spec B-002"#;
        let found = find_citations_in_source_line(Path::new("/abs/src/x.rs"), line);
        assert_eq!(found.len(), 1);
        assert_eq!(&line[found[0].byte_range.clone()], "B-002");
        let lists = find_citation_lists_in_source_line(Path::new("src/x.rs"), line);
        assert_eq!(lists.len(), 1);
        assert_eq!(&line[lists[0].keyword.clone()], "@spec");
        assert_eq!(lists[0].keyword.start, 26);
    }

    const NEW_CODE_EXTENSIONS: &[(&str, &str)] = &[
        ("sh", "#"),
        ("bash", "#"),
        ("zsh", "#"),
        ("fish", "#"),
        ("ps1", "#"),
        ("mjs", "//"),
        ("cjs", "//"),
        ("mts", "//"),
        ("cts", "//"),
        ("sql", "--"),
        ("tf", "#"),
        ("hcl", "//"),
        ("proto", "//"),
        ("php", "#"),
        ("ex", "#"),
        ("exs", "#"),
        ("hs", "--"),
        ("dart", "//"),
        ("lua", "--"),
        ("sc", "//"),
        ("sbt", "//"),
        ("kts", "//"),
        ("groovy", "//"),
        ("gradle", "//"),
        ("clj", ";"),
        ("cljs", ";"),
        ("cljc", ";"),
        ("zig", "//"),
    ];

    #[test]
    fn common_file_types_are_code_and_test() {
        for (ext, opener) in NEW_CODE_EXTENSIONS {
            let line = format!("{opener} @spec A-001\n");
            let code = scan(&line, &format!("src/x.{ext}"));
            assert_eq!(code.len(), 1, "src/x.{ext}");
            assert_eq!(code[0].kind, CitationKind::Code, "src/x.{ext}");
            let test = scan(&line, &format!("tests/x.{ext}"));
            assert_eq!(test.len(), 1, "tests/x.{ext}");
            assert_eq!(test[0].kind, CitationKind::Test, "tests/x.{ext}");
        }
    }

    #[test]
    fn previously_recognised_extensions_stay_code() {
        for (ext, opener) in [
            ("rs", "//"),
            ("ts", "//"),
            ("tsx", "//"),
            ("js", "//"),
            ("jsx", "//"),
            ("py", "#"),
            ("go", "//"),
            ("java", "//"),
            ("scala", "//"),
            ("rb", "#"),
            ("kt", "//"),
            ("swift", "//"),
            ("cs", "//"),
            ("cpp", "//"),
            ("c", "//"),
            ("h", "//"),
            ("hpp", "//"),
        ] {
            let line = format!("{opener} @spec A-001\n");
            let code = scan(&line, &format!("src/x.{ext}"));
            assert_eq!(code.len(), 1, "src/x.{ext}");
            assert_eq!(code[0].kind, CitationKind::Code, "src/x.{ext}");
        }
    }

    #[test]
    fn data_and_prose_files_stay_other() {
        for path in [
            "README.md",
            "a.yaml",
            "x.json",
            "x.txt",
            "Makefile",
            "x.toml",
        ] {
            let content = if path == "x.json" {
                r#"{"spec_ids": ["A-001"]}"#
            } else {
                "@spec A-001\n"
            };
            let out = scan(content, path);
            assert_eq!(out.len(), 1, "{path}");
            assert_eq!(out[0].kind, CitationKind::Other, "{path}");
        }
        assert_eq!(
            scan("- @spec A-001\n", "docs/specs/a-specs.md")[0].kind,
            CitationKind::Spec
        );
    }

    #[test]
    fn new_file_types_require_a_comment() {
        for (content, path, want) in [
            (r##"echo "# @spec A-001""##, "src/x.sh", None),
            ("x=1 # @spec A-001", "src/x.sh", Some("A-001")),
            ("SELECT '-- @spec A-001';", "db/x.sql", None),
            ("SELECT 1; -- @spec A-001", "db/x.sql", Some("A-001")),
            ("/* @spec A-001 */", "db/x.sql", Some("A-001")),
            (r#"(def s "; @spec A-001")"#, "src/x.clj", None),
            ("'foo ; @spec A-001", "src/x.clj", Some("A-001")),
            (r##"name = "# @spec A-001""##, "infra/x.tf", None),
            ("// @spec A-001", "infra/x.tf", Some("A-001")),
            ("# @spec A-001", "infra/x.hcl", Some("A-001")),
            ("x' = 1 -- @spec A-001", "src/x.hs", Some("A-001")),
            (r#"s = "-- @spec A-001""#, "src/x.lua", None),
            ("local x = 1 -- @spec A-001", "src/x.lua", Some("A-001")),
            ("$s = '# @spec A-001';", "src/x.php", None),
            ("$x = 1; // @spec A-001", "src/x.php", Some("A-001")),
            ("const c = 'a'; // @spec A-001", "src/x.zig", Some("A-001")),
            (r#"SELECT a - -b, "@spec A-001""#, "db/x.sql", None),
            ("$x = 1; # @spec A-001", "src/x.php", Some("A-001")),
            (r#"s = "-- @spec A-001""#, "src/x.hs", None),
            (r#"const s = "// @spec A-001";"#, "src/x.zig", None),
            (
                "(defmacro m [x] `(do ~x)) ; @spec A-001",
                "src/x.clj",
                Some("A-001"),
            ),
            ("# @spec A-001", "src/x.rs", None),
            ("/* @spec A-001 */", "src/x.php", Some("A-001")),
            ("/* @spec A-001 */", "infra/x.tf", Some("A-001")),
            ("/* @spec A-001 */", "src/x.lua", None),
            ("/* @spec A-001 */", "src/x.hs", None),
            ("/* @spec A-001 */", "src/x.zig", None),
            ("/* @spec A-001 */", "src/x.clj", None),
            ("/* @spec A-001 */", "src/x.sh", None),
        ] {
            let found = scan(content, path);
            let got: Vec<&str> = found.iter().map(|c| c.id.as_str()).collect();
            assert_eq!(
                got,
                want.into_iter().collect::<Vec<_>>(),
                "{path}: {content}"
            );
            assert!(found.iter().all(|c| c.kind == CitationKind::Code), "{path}");
        }
    }

    /// Shell `'…'` and SQL strings have no escapes, a shell `\` outside a
    /// string escapes the next byte, and PowerShell escapes with a backtick.
    #[test]
    fn string_escapes_follow_the_language() {
        for (content, path, line) in [
            (r"echo 'it'\''s' # @spec A-001", "src/x.sh", 1),
            ("grep -c \\\" f\n# @spec A-001", "src/x.sh", 2),
            (r"echo 'C:\' # @spec A-001", "src/x.sh", 1),
            (r#"$s = "a`"b" # @spec A-001"#, "src/x.ps1", 1),
            (r"$p = 'C:\' # @spec A-001", "src/x.ps1", 1),
            (
                r"SELECT * FROM f WHERE p = 'C:\' -- @spec A-001",
                "db/x.sql",
                1,
            ),
        ] {
            let found = scan(content, path);
            let got: Vec<(usize, &str)> = found.iter().map(|c| (c.line, c.id.as_str())).collect();
            assert_eq!(got, [(line, "A-001")], "{path}: {content}");
        }
    }

    #[test]
    fn classifies_spec_doc_paths() {
        let out = scan("- @spec AUTH-001\n", "docs/specs/auth-specs.md");
        assert_eq!(out[0].kind, CitationKind::Spec);
    }

    #[test]
    fn markdown_under_tests_directory_is_not_classified_as_test() {
        // Doc fixtures often live under `tests/fixtures/…/foo.md`; a
        // `.md` extension wins over the path-component heuristic so
        // illustrative `@spec` examples don't get treated as real
        // test citations.
        let out = scan(
            "@spec AUTH-001 — illustrative example\n",
            "crates/cli/tests/fixtures/sample.md",
        );
        assert_eq!(out[0].kind, CitationKind::Other);
    }

    #[test]
    fn code_extensions_are_the_comment_syntax_table() {
        // The quoted extensions in `comment_syntax_for`'s match.
        let source = include_str!("source.rs");
        let start = source.find("fn comment_syntax_for").unwrap();
        let end = start + source[start..].find("_ => None").unwrap();
        let mut table: Vec<&str> = source[start..end].split('"').skip(1).step_by(2).collect();
        let mut listed = CODE_EXTENSIONS.to_vec();
        table.sort_unstable();
        listed.sort_unstable();
        assert_eq!(listed, table);
        for ext in CODE_EXTENSIONS {
            assert!(
                comment_syntax_for(Path::new(&format!("x.{ext}"))).is_some(),
                "{ext}"
            );
        }
    }

    #[test]
    fn yaml_files_classify_as_other() {
        let out = scan("# @spec AUTH-001\n", "ci/pipeline.yaml");
        assert_eq!(out[0].kind, CitationKind::Other);
    }

    #[test]
    fn files_under_an_evals_directory_are_tests() {
        for (path, comment) in [
            ("evals/c1/case.yaml", "#"),
            ("evals/c1/case.yml", "#"),
            ("skills/x/evals/evals.json", ""),
            ("evals/run.py", "#"),
        ] {
            let content = if comment.is_empty() {
                r#"{"spec_ids": ["AUTH-001"]}"#.to_owned()
            } else {
                format!("{comment} @spec AUTH-001\n")
            };
            let out = scan(&content, path);
            assert_eq!(out[0].kind, CitationKind::Test, "{path}");
        }
    }

    #[test]
    fn evals_does_not_change_the_other_rules() {
        for (path, comment, kind) in [
            ("evals/README.md", "", CitationKind::Other),
            ("src/eval/mod.rs", "//", CitationKind::Code),
            ("tests/cases/a.yaml", "#", CitationKind::Other),
            ("docs/specs/evals/x.yaml", "#", CitationKind::Spec),
        ] {
            let out = scan(&format!("{comment} @spec AUTH-001\n"), path);
            assert_eq!(out[0].kind, kind, "{path}");
        }
    }

    #[test]
    fn scan_path_skips_paths_listed_in_dot_ignore_outside_git() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("tests/fixtures")).unwrap();
        fs::write(root.join("tests/fixtures/a.rs"), "// @spec A-001\n").unwrap();
        fs::write(root.join("tests/b.rs"), "// @spec B-001\n").unwrap();
        fs::write(root.join(".ignore"), "tests/fixtures/\n").unwrap();

        let ids: Vec<String> = scan_path(root)
            .iter()
            .map(|c| c.id.as_str().to_owned())
            .collect();
        assert_eq!(ids, vec!["B-001".to_owned()]);
    }

    #[test]
    fn scan_path_walks_directory_respecting_gitignore() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // `.gitignore` rules only apply inside a git repo; create a
        // minimal `.git` marker so `WalkBuilder` activates them.
        fs::create_dir(root.join(".git")).unwrap();

        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/a.rs"), "// @spec A-001\n").unwrap();
        fs::write(root.join("src/b.rs"), "// no marker AUTH-001\n").unwrap();
        fs::write(root.join("ignored.txt"), "// @spec AUTH-002\n").unwrap();
        fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();

        let citations = scan_path(root);

        // Only src/a.rs should contribute; src/b.rs has no `@spec`, and
        // ignored.txt is filtered out by .gitignore.
        assert_eq!(citations.len(), 1);
        assert!(citations[0].file.ends_with("a.rs"));
        assert!(citations[0].file.starts_with(root));
        assert_eq!(citations[0].id.as_str(), "A-001");
    }

    #[test]
    fn would_scan_honours_ignore_rules_from_above_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        fs::create_dir_all(repo.join(".git/info")).unwrap();
        fs::write(repo.join(".gitignore"), "generated/\n").unwrap();
        fs::write(repo.join(".git/info/exclude"), "excluded/\n").unwrap();
        let root = repo.join("svc");
        for rel in [
            "generated/tests/x_test.rs",
            "excluded/tests/y_test.rs",
            "src/z.rs",
        ] {
            let path = root.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "// @spec A-001\n").unwrap();
        }
        let scanned: Vec<PathBuf> = scan_path(&root).into_iter().map(|c| c.file).collect();
        assert_eq!(scanned, [root.join("src/z.rs")]);
        assert!(!would_scan(&root, &root.join("generated/tests/x_test.rs")));
        assert!(!would_scan(&root, &root.join("excluded/tests/y_test.rs")));
        assert!(would_scan(&root, &root.join("src/z.rs")));
    }

    /// Writes `content` at `root/rel` and returns the kinds `scan_path(root)`
    /// assigns, in path order.
    fn kinds_under(root: &Path, files: &[(&str, &str)]) -> Vec<(String, CitationKind)> {
        for (rel, content) in files {
            let path = root.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        scan_path(root)
            .into_iter()
            .map(|c| {
                let rel = c
                    .file
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                (rel, c.kind)
            })
            .collect()
    }

    #[test]
    fn a_test_directory_above_the_repo_does_not_make_code_a_test() {
        let dir = tempfile::tempdir().unwrap();
        for parent in ["test", "tests", "work/test"] {
            let root = dir.path().join(parent).join("repo");
            assert_eq!(
                kinds_under(&root, &[("src/a.rs", "// @spec A-001\n")]),
                vec![("src/a.rs".to_string(), CitationKind::Code)],
                "parent {parent}"
            );
        }
    }

    #[test]
    fn a_docs_specs_directory_above_the_repo_does_not_make_markdown_a_spec() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("docs/specs/repo");
        assert_eq!(
            kinds_under(&root, &[("notes.md", "@spec A-001\n")]),
            vec![("notes.md".to_string(), CitationKind::Other)]
        );
    }

    #[test]
    fn directories_inside_the_repo_still_classify() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("plain/repo");
        assert_eq!(
            kinds_under(
                &root,
                &[
                    ("docs/specs/x.md", "@spec A-001\n"),
                    ("src/a.rs", "// @spec A-002\n"),
                    ("tests/a.rs", "// @spec A-003\n"),
                ]
            ),
            vec![
                ("docs/specs/x.md".to_string(), CitationKind::Spec),
                ("src/a.rs".to_string(), CitationKind::Code),
                ("tests/a.rs".to_string(), CitationKind::Test),
            ]
        );
    }

    #[test]
    fn a_repo_root_named_tests_classifies_like_any_other() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("tests");
        assert_eq!(
            kinds_under(&root, &[("src/a.rs", "// @spec A-001\n")]),
            vec![("src/a.rs".to_string(), CitationKind::Code)]
        );
    }

    #[test]
    fn a_single_file_root_classifies_by_file_name() {
        let dir = tempfile::tempdir().unwrap();
        let test_dir = dir.path().join("test");
        fs::create_dir_all(&test_dir).unwrap();
        let go = test_dir.join("x_test.go");
        let rs = test_dir.join("a.rs");
        fs::write(&go, "// @spec A-001\n").unwrap();
        fs::write(&rs, "// @spec A-002\n").unwrap();

        let kinds = |p: &Path| scan_path(p).into_iter().map(|c| c.kind).collect::<Vec<_>>();
        assert_eq!(kinds(&go), vec![CitationKind::Test]);
        assert_eq!(kinds(&rs), vec![CitationKind::Code]);
        assert_eq!(scan_path(&rs)[0].file, rs);
    }

    #[test]
    fn scan_path_returns_citations_in_path_then_line_order() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // Created out of the expected order. Some filesystems (APFS) walk
        // sorted anyway, so `sort_citations_orders_by_file_then_line` is
        // what pins the sort itself.
        let files = [
            "tests/z.rs",
            "src/b.rs",
            "src/a.rs",
            "docs/x.md",
            "m/k9.rs",
            "m/k3.rs",
            "m/k7.rs",
            "m/k1.rs",
            "m/k5.rs",
            "m/k8.rs",
            "m/k2.rs",
            "m/k6.rs",
            "m/k4.rs",
        ];
        for f in files {
            let p = root.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, "// @spec A-001\n// @spec A-002\n").unwrap();
        }

        let got: Vec<(String, usize)> = scan_path(root)
            .into_iter()
            .map(|c| {
                let rel = c.file.strip_prefix(root).unwrap();
                (rel.to_string_lossy().replace('\\', "/"), c.line)
            })
            .collect();
        let expect_files = [
            "docs/x.md",
            "m/k1.rs",
            "m/k2.rs",
            "m/k3.rs",
            "m/k4.rs",
            "m/k5.rs",
            "m/k6.rs",
            "m/k7.rs",
            "m/k8.rs",
            "m/k9.rs",
            "src/a.rs",
            "src/b.rs",
            "tests/z.rs",
        ];
        let expected: Vec<(String, usize)> = expect_files
            .iter()
            .flat_map(|f| [((*f).to_owned(), 1), ((*f).to_owned(), 2)])
            .collect();
        assert_eq!(got, expected);
    }

    #[test]
    fn sort_citations_orders_by_file_then_line() {
        let cite = |file: &str, line: usize, id: &str| SpecCitation {
            id: SpecId::parse(id).unwrap(),
            file: PathBuf::from(file),
            line,
            kind: CitationKind::Code,
        };
        let mut got = vec![
            cite("b.rs", 1, "C-001"),
            cite("a.rs", 2, "D-001"),
            cite("a.rs", 1, "B-002"),
            cite("a.rs", 1, "A-001"),
        ];
        sort_citations(&mut got);
        let got: Vec<(&str, usize, &str)> = got
            .iter()
            .map(|c| (c.file.to_str().unwrap(), c.line, c.id.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("a.rs", 1, "B-002"),
                ("a.rs", 1, "A-001"),
                ("a.rs", 2, "D-001"),
                ("b.rs", 1, "C-001"),
            ]
        );
    }

    #[test]
    fn scan_path_keeps_textual_order_of_ids_on_one_line() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.rs"), "// @spec B-002, A-001\n").unwrap();
        let ids: Vec<(String, usize)> = scan_path(dir.path())
            .into_iter()
            .map(|c| (c.id.as_str().to_owned(), c.line))
            .collect();
        assert_eq!(ids, vec![("B-002".to_owned(), 1), ("A-001".to_owned(), 1)]);
    }

    #[test]
    fn scan_path_handles_binary_files_gracefully() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        fs::write(root.join("binary.bin"), [0u8, 1, 2, 0xff]).unwrap();
        fs::write(root.join("good.rs"), "// @spec GOOD-001\n").unwrap();

        let citations = scan_path(root);
        assert_eq!(citations.len(), 1);
        assert_eq!(citations[0].id.as_str(), "GOOD-001");
    }

    #[test]
    fn find_citations_in_line_returns_byte_ranges() {
        let line = "// @spec AUTH-001, AUTH-002 trailing comment";
        let cits = find_citations_in_line(line);
        assert_eq!(cits.len(), 2);
        assert_eq!(cits[0].id.as_str(), "AUTH-001");
        assert_eq!(&line[cits[0].byte_range.clone()], "AUTH-001");
        assert_eq!(cits[1].id.as_str(), "AUTH-002");
        assert_eq!(&line[cits[1].byte_range.clone()], "AUTH-002");
    }

    fn ids(line: &str) -> Vec<String> {
        find_citations_in_line(line)
            .into_iter()
            .map(|c| c.id.as_str().to_owned())
            .collect()
    }

    #[test]
    fn prose_after_citation_is_not_cited() {
        let found: Vec<_> = scan("// @spec AUTH-001 — hashes with SHA-256\n", "src/a.rs")
            .into_iter()
            .map(|c| c.id.as_str().to_owned())
            .collect();
        assert_eq!(found, vec!["AUTH-001"]);
    }

    #[test]
    fn citation_list_ends_at_first_non_id_token() {
        let cases: [(&str, &[&str]); 9] = [
            ("// @spec A-1, A-2 — per RFC-7231", &["A-1", "A-2"]),
            ("// @spec A-1: UTF-8 only", &["A-1"]),
            ("// @spec A-1. ISO-8601 dates", &["A-1"]),
            ("// (@spec A-1) B-2", &["A-1"]),
            ("// @spec A-1, A-2:B-3", &["A-1", "A-2"]),
            ("/* @spec A-1 */ uses AES-128", &["A-1"]),
            ("<!-- @spec A-1 --> HTTP-2", &["A-1"]),
            ("// @spec A-1 per the spec, B-2", &["A-1"]),
            ("// @spec A-1,, B-2", &["A-1"]),
        ];
        for (line, want) in cases {
            assert_eq!(ids(line), want, "line: {line}");
        }
    }

    #[test]
    fn an_id_shaped_word_after_only_whitespace_is_in_the_list() {
        assert_eq!(ids("// @spec A-1 SHA-256"), ["A-1", "SHA-256"]);
        assert_eq!(ids("// @spec A-1 — SHA-256"), ["A-1"]);
        assert_eq!(ids("// @spec A-1: SHA-256"), ["A-1"]);
    }

    #[test]
    fn id_before_the_keyword_is_not_cited() {
        assert_eq!(ids("let h = SHA-256; // @spec A-1"), ["A-1"]);
    }

    #[test]
    fn each_keyword_starts_its_own_list() {
        assert_eq!(ids("// @spec A-1 @spec B-2, B-3"), ["A-1", "B-2", "B-3"]);
        assert_eq!(ids("// @spec A-1 and @spec B-2"), ["A-1", "B-2"]);
    }

    #[test]
    fn whitespace_and_comma_lists_are_cited() {
        assert_eq!(ids("// @spec A-1 A-2"), ["A-1", "A-2"]);
        assert_eq!(ids("// @spec A-1,A-2 ,  A-3"), ["A-1", "A-2", "A-3"]);
    }

    #[test]
    fn keyword_must_be_followed_by_whitespace() {
        assert_eq!(ids("// @spec:A-1"), Vec::<String>::new());
        assert_eq!(ids("// @spec"), Vec::<String>::new());
    }

    #[test]
    fn no_digit_token_inside_a_list_does_not_end_it() {
        assert_eq!(ids("// @spec A-B, A-1"), ["A-1"]);
        assert_eq!(ids("// @spec A-1, A-B, A-2"), ["A-1", "A-2"]);
    }

    #[test]
    fn list_byte_ranges_are_bytes_after_a_multibyte_prefix() {
        let line = "é // @spec A-1";
        let cits = find_citations_in_line(line);
        assert_eq!(cits.len(), 1);
        assert_eq!(cits[0].byte_range, 12..15);
        assert_eq!(&line[cits[0].byte_range.clone()], "A-1");
    }

    #[test]
    fn list_byte_ranges_slice_back_to_their_ids() {
        let line = "x // @spec A-1, B-2 — SHA-256";
        let cits = find_citations_in_line(line);
        assert_eq!(cits.len(), 2);
        assert_eq!(cits[0].byte_range, 11..14);
        assert_eq!(&line[cits[0].byte_range.clone()], "A-1");
        assert_eq!(cits[1].byte_range, 16..19);
        assert_eq!(&line[cits[1].byte_range.clone()], "B-2");
    }

    #[test]
    fn find_citations_in_line_ignores_lines_without_at_spec() {
        let found = find_citations_in_line("const NAMES = ['AUTH-001'];");
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn citation_paths_are_returned_verbatim() {
        let mut out: Vec<SpecCitation> = Vec::new();
        scan_content(
            "// @spec AUTH-001\n",
            Path::new("relative/path/auth.rs"),
            &mut out,
        );
        assert_eq!(out[0].file, PathBuf::from("relative/path/auth.rs"));
    }

    // ── PathClassifier ───────────────────────────────────────────────────

    fn classifier(tests: &[&str], code: &[&str]) -> PathClassifier {
        let doc = crate::model::ArrowDoc {
            path: PathBuf::from("docs/arrows/a.md"),
            references: crate::model::ArrowReferences {
                tests: tests.iter().map(|b| (*b).to_owned()).collect(),
                code: code.iter().map(|b| (*b).to_owned()).collect(),
                ..Default::default()
            },
            unrecognized_reference_sections: vec![],
        };
        PathClassifier::from_arrow_docs(&[doc])
    }

    fn kind(c: &PathClassifier, path: &str) -> CitationKind {
        c.classify(Path::new(path))
    }

    #[test]
    fn a_declared_test_file_is_a_test() {
        let c = classifier(&["checks/smoke.sh"], &[]);
        assert_eq!(kind(&c, "checks/smoke.sh"), CitationKind::Test);
        assert_eq!(kind(&c, "checks/other.sh"), CitationKind::Code);
    }

    #[test]
    fn a_declared_test_directory_covers_everything_under_it_by_component() {
        let c = classifier(&["scenarios/"], &[]);
        assert_eq!(kind(&c, "scenarios/a/b.yaml"), CitationKind::Test);
        assert_eq!(kind(&c, "scenarios/plan.md"), CitationKind::Test);
        assert_eq!(kind(&c, "scenarios-old/a.yaml"), CitationKind::Other);
        assert_eq!(kind(&c, "scenarios"), CitationKind::Test);
    }

    #[test]
    fn declared_code_turns_other_files_into_code() {
        let c = classifier(&[], &["deploy/k8s.yaml", "tools/Makefile"]);
        assert_eq!(kind(&c, "deploy/k8s.yaml"), CitationKind::Code);
        assert_eq!(kind(&c, "tools/Makefile"), CitationKind::Code);
        assert_eq!(kind(&c, "deploy/other.yaml"), CitationKind::Other);
    }

    #[test]
    fn declared_code_never_turns_a_conventional_test_into_code() {
        let c = classifier(&[], &["crates/core/"]);
        assert_eq!(kind(&c, "crates/core/tests/it.rs"), CitationKind::Test);
        assert_eq!(kind(&c, "crates/core/src/lib.rs"), CitationKind::Code);
        assert_eq!(kind(&c, "crates/core/README.md"), CitationKind::Code);
    }

    #[test]
    fn a_path_declared_as_both_test_and_code_is_a_test() {
        let c = classifier(&["checks/"], &["checks/"]);
        assert_eq!(kind(&c, "checks/smoke.sh"), CitationKind::Test);
    }

    #[test]
    fn decorated_bullets_resolve_and_prose_and_absolute_paths_are_ignored() {
        let c = classifier(
            &[
                "`e2e/` — browser suite",
                "`a.py` (12 tests)",
                "./local/run.sh",
                "the smoke checks in CI",
                "/abs/x.sh",
            ],
            &[],
        );
        assert_eq!(kind(&c, "e2e/login.ts"), CitationKind::Test);
        assert_eq!(kind(&c, "a.py"), CitationKind::Test);
        assert_eq!(kind(&c, "local/run.sh"), CitationKind::Test);
        assert_eq!(kind(&c, "abs/x.sh"), CitationKind::Code);
        assert_eq!(
            c,
            classifier(&["e2e/", "a.py", "local/run.sh"], &[]),
            "prose and absolute bullets add no entry"
        );
    }

    #[test]
    fn a_bare_file_name_without_a_known_extension_is_not_a_declaration() {
        // The same rule `reference-coherence` uses to decide what is a path.
        let c = classifier(&[], &["Makefile"]);
        assert_eq!(kind(&c, "Makefile"), CitationKind::Other);
    }

    #[test]
    fn the_default_classifier_applies_only_the_conventions() {
        let c = PathClassifier::default();
        for (path, expected) in [
            ("checks/smoke.sh", CitationKind::Code),
            ("scenarios/a/b.yaml", CitationKind::Other),
            ("deploy/k8s.yaml", CitationKind::Other),
            ("crates/core/tests/it.rs", CitationKind::Test),
            ("docs/specs/x.md", CitationKind::Spec),
            ("evals/c1/case.yaml", CitationKind::Test),
        ] {
            assert_eq!(kind(&c, path), expected, "{path}");
        }
    }

    #[test]
    fn scan_path_with_classifies_by_the_declarations() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("checks")).unwrap();
        fs::write(root.join("checks/smoke.sh"), "# @spec A-001\n").unwrap();
        let kinds: Vec<CitationKind> = scan_path_with(root, &classifier(&["checks/"], &[]))
            .iter()
            .map(|c| c.kind)
            .collect();
        assert_eq!(kinds, vec![CitationKind::Test]);
        let kinds: Vec<CitationKind> = scan_path(root).iter().map(|c| c.kind).collect();
        assert_eq!(kinds, vec![CitationKind::Code]);
    }

    fn assert_none<T: std::fmt::Debug>(found: &[T]) {
        assert_eq!(found.len(), 0, "{found:?}");
    }

    /// `(line, id, text sliced by the range)` for each citation.
    fn json_ids(text: &str) -> Vec<(usize, String, String)> {
        let lines: Vec<&str> = text.lines().collect();
        find_spec_ids_citations(text)
            .into_iter()
            .map(|c| {
                (
                    c.line,
                    c.id.to_string(),
                    lines[c.line][c.byte_range.clone()].to_owned(),
                )
            })
            .collect()
    }

    fn t(line: usize, id: &str) -> (usize, String, String) {
        (line, id.to_owned(), id.to_owned())
    }

    #[test]
    fn spec_ids_on_one_line_slice_to_the_ids() {
        assert_eq!(
            json_ids(r#"{"text": "x", "spec_ids": ["AUTH-001", "AUTH-002"]}"#),
            vec![t(0, "AUTH-001"), t(0, "AUTH-002")]
        );
    }

    #[test]
    fn spec_ids_spread_over_lines_get_their_own_lines() {
        let text = "{\n  \"spec_ids\": [\n    \"A-1\",\n    \"A-2\"\n  ]\n}\n";
        assert_eq!(json_ids(text), vec![t(2, "A-1"), t(3, "A-2")]);
        let crlf = text.replace('\n', "\r\n");
        assert_eq!(json_ids(&crlf), vec![t(2, "A-1"), t(3, "A-2")]);
    }

    #[test]
    fn empty_spec_ids_cite_nothing() {
        assert_none(&json_ids(r#"{"spec_ids" : [ ]}"#));
        assert_none(&json_ids(r#"{"spec_ids":[]}"#));
    }

    #[test]
    fn spec_ids_are_found_at_any_depth_and_twice_on_a_line() {
        let text = r#"{"evals": [{"assertions": [{"spec_ids": ["A-1"]}], "follow_up": {"assertions": [{"spec_ids": ["B-2"]}, {"spec_ids": ["C-3"]}]}}]}"#;
        assert_eq!(json_ids(text), vec![t(0, "A-1"), t(0, "B-2"), t(0, "C-3")]);
    }

    #[test]
    fn invalid_entries_are_skipped_and_a_non_string_ends_the_list() {
        assert_eq!(
            json_ids(r#"{"spec_ids": ["A-1", "todo", "a-2", "SHA", 7, "B-2"]}"#),
            vec![t(0, "A-1")]
        );
    }

    #[test]
    fn spec_ids_that_are_not_an_array_of_strings_cite_nothing() {
        assert_none(&json_ids(r#"{"spec_ids": "A-1"}"#));
        assert_none(&json_ids(r#"{"spec_ids": [{"id": "A-1"}]}"#));
    }

    #[test]
    fn other_keys_cite_nothing() {
        assert_none(&json_ids(r#"{"spec_id": ["A-1"]}"#));
        assert_none(&json_ids(r#"{"my_spec_ids": ["A-1"]}"#));
        assert_none(&json_ids(r#"{"spec_ids_old": ["A-1"]}"#));
    }

    #[test]
    fn spec_ids_text_inside_a_string_cites_nothing() {
        assert_none(&json_ids(r#"{"prompt": "write \"spec_ids\": [\"A-1\"]"}"#));
    }

    #[test]
    fn spec_ids_with_an_escaped_opening_quote_cites_nothing() {
        assert_none(&json_ids(r#"{"say \"spec_ids": ["A-1"]}"#));
    }

    #[test]
    fn a_truncated_file_keeps_the_complete_entries() {
        assert_eq!(json_ids(r#"{"spec_ids": ["A-1", "A-"#), vec![t(0, "A-1")]);
        assert_none(&json_ids(r#"{"spec_ids": ["#));
        assert_none(&json_ids(r#"{"spec_ids""#));
    }

    #[test]
    fn non_ascii_text_before_the_key_keeps_byte_ranges_right() {
        assert_eq!(
            json_ids(r#"{"text": "café — ✓", "spec_ids": ["A-1"]}"#),
            vec![t(0, "A-1")]
        );
    }

    #[test]
    fn duplicate_entries_are_two_citations() {
        assert_eq!(
            json_ids(r#"{"spec_ids": ["A-1", "A-1"]}"#),
            vec![t(0, "A-1"), t(0, "A-1")]
        );
    }

    fn text_ids(path: &str, text: &str) -> Vec<(usize, String)> {
        find_citations_in_text(Path::new(path), text)
            .into_iter()
            .map(|c| (c.line, c.id.to_string()))
            .collect()
    }

    #[test]
    fn in_json_only_spec_ids_cite() {
        let text = "{\"note\": \"@spec A-1\",\n \"spec_ids\": [\"A-2\"]}\n";
        assert_eq!(text_ids("x.json", text), vec![(1, "A-2".to_owned())]);
        assert_none(&text_ids("x.json", r#"{"note": "@spec A-1"}"#));
        assert_none(&find_citations_in_source_line(
            Path::new("x.json"),
            r#"{"note": "@spec A-1"}"#,
        ));
        assert_none(&find_citation_lists_in_source_line(
            Path::new("dir/x.json"),
            r#"{"note": "@spec A-1"}"#,
        ));
    }

    #[test]
    fn outside_json_spec_ids_are_not_read() {
        let text = "{\"note\": \"@spec A-1\", \"spec_ids\": [\"A-2\"]}\n";
        assert_eq!(text_ids("x.yaml", text), vec![(0, "A-1".to_owned())]);
        assert_eq!(text_ids("x.md", text), vec![(0, "A-1".to_owned())]);
        assert_none(&text_ids("x.rs", text));
        assert_eq!(text_ids("x.JSON", text), vec![(0, "A-1".to_owned())]);
    }

    #[test]
    fn text_citations_are_sorted_by_line_and_column() {
        let text = "// @spec B-2 A-1\nfn x() {}\n// @spec C-3\n";
        let got: Vec<(usize, usize, String)> = find_citations_in_text(Path::new("a.rs"), text)
            .into_iter()
            .map(|c| (c.line, c.byte_range.start, c.id.to_string()))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, 9, "B-2".to_owned()),
                (0, 13, "A-1".to_owned()),
                (2, 9, "C-3".to_owned())
            ]
        );
    }

    #[test]
    fn scanning_a_json_file_records_spec_ids_with_their_lines() {
        let text = "{\n  \"prompt\": \"@spec X-9\",\n  \"spec_ids\": [\n    \"A-1\"\n  ]\n}\n";
        let got: Vec<(String, usize, CitationKind)> = scan(text, "evals/evals.json")
            .into_iter()
            .map(|c| (c.id.to_string(), c.line, c.kind))
            .collect();
        assert_eq!(got, vec![("A-1".to_owned(), 4, CitationKind::Test)]);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod raw_string_tests {
    use super::*;

    fn rust_comment(line: &str) -> Option<usize> {
        comment_start(line, &RUST)
    }

    #[test]
    fn raw_string_with_inner_quotes_hides_comment_opener() {
        assert_eq!(
            rust_comment(r##"let s = r#"let x = "// @spec A-1";"#;"##),
            None
        );
    }

    #[test]
    fn comment_after_raw_string_is_found() {
        let line = "let s = r#\"a \"b\"\"#; // @spec A-1";
        assert_eq!(rust_comment(line), line.find("//"));
    }

    #[test]
    fn plain_raw_and_byte_raw_strings() {
        assert_eq!(rust_comment(r#"let s = r"// no"; "#), None);
        assert_eq!(rust_comment(r##"let s = br#"// no"#;"##), None);
    }

    #[test]
    fn identifier_ending_in_r_is_not_a_raw_string() {
        let line = r#"for"x" // @spec A-1"#;
        assert_eq!(rust_comment(line), line.find("//"));
    }

    #[test]
    fn unclosed_raw_string_swallows_the_line() {
        assert_eq!(rust_comment("let s = r#\"open // @spec A-1"), None);
    }

    #[test]
    fn c_raw_string_hides_comment_opener() {
        assert_eq!(rust_comment(r##"let s = cr#"a "// @spec A-1"#;"##), None);
    }

    #[test]
    fn quote_and_fewer_hashes_do_not_close_a_raw_string() {
        assert_eq!(rust_comment(r###"r##"a "# // x"##"###), None);
    }

    #[test]
    fn odd_inner_quote_in_raw_string_does_not_hide_trailing_comment() {
        let line = r##"let s = r#"a "b"#; // @spec A-1"##;
        assert_eq!(rust_comment(line), line.find("//"));
    }

    #[test]
    fn identifier_ending_in_r_before_hash_is_not_a_raw_string() {
        let line = r##"xr#"a " // @spec A-1 "#"##;
        assert_eq!(rust_comment(line), line.find("//"));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod code_span_tests {
    use super::*;

    fn cited(path: &str, line: &str) -> Vec<String> {
        find_citations_in_text(Path::new(path), line)
            .into_iter()
            .map(|c| c.id.to_string())
            .collect()
    }

    #[test]
    fn a_code_span_is_found_where_an_indented_comment_starts() {
        assert_eq!(
            cited("a.rs", "    /// write `@spec A-9` here; @spec A-1\n"),
            ["A-1"]
        );
        let deep = format!("{}/// write `@spec A-9` here; @spec A-1\n", " ".repeat(24));
        assert_eq!(cited("a.rs", &deep), ["A-1"]);
    }

    #[test]
    fn a_javascript_regex_literal_ends_where_its_rules_say() {
        let one = |line: &str| assert_eq!(cited("a.js", line), ["A-1"], "{line}");
        // An escaped `/`, a `/` in a class, a `]` closing it, flags after it.
        one("const r = /\\/\"/; // @spec A-1\n");
        one("const r = /[/\"]/; // @spec A-1\n");
        one("const r = /[a]\"/; // @spec A-1\n");
        one("const r = /'/; // @spec A-1\n");
        one("const r = /'/gi; // @spec A-1\n");
        // A division is no regex, even with a `/` later on the line.
        one("x = a / b + \"/\"; // @spec A-1\n");
        one("x = foo$return / 2 + \"/\"; // @spec A-1\n");
        // A regex may start after `return`.
        one("  return /\"/.test(s); // @spec A-1\n");
        // The comment right after the closing `/`, and a body that would
        // start another regex if the closing `/` were read again.
        one("const r = /a/// @spec A-1\n");
        one("const r = /=/; // @spec A-1\n");
        // One that does not close on the line is no panic.
        let _ = cited("a.js", "const r = /abc\n");
    }

    #[test]
    fn a_template_interpolation_follows_braces_and_strings() {
        let one = |line: &str| assert_eq!(cited("a.js", line), ["A-1"], "{line}");
        one("const s = `${ {a: 1}[\"`\"] }`; // @spec A-1\n");
        one("const s = `${ \"`\" }`; // @spec A-1\n");
        // An escaped backtick, and a `$` that starts no interpolation.
        one("const s = `a\\`b`; // @spec A-1\n");
        one("const s = `$x`; // @spec A-1\n");
        let _ = cited("a.js", "const s = `${ a\n");
    }

    #[test]
    fn the_state_after_a_closed_comment_or_string_carries_on() {
        // A template opened after a block comment closed on the same line.
        let text = "a = 1; /*n*/ const s = `\n// @spec A-1\n`;\n";
        assert!(cited("a.js", text).is_empty(), "inside the template");
        let text = "/* start\ncomment text */ const s = `\n// @spec A-1\n`;\n";
        assert!(cited("a.js", text).is_empty(), "inside the template");
        let text = "/* start\nend */ `\n// @spec A-1\n`;\n";
        assert!(cited("a.js", text).is_empty(), "inside the template");
        let text = "/*nn*/`\n// @spec A-1\n`;\n";
        assert!(cited("a.js", text).is_empty(), "inside the template");
        // A raw string's backslash escapes nothing; a char literal's does.
        assert_eq!(cited("a.rs", "let s = r\"\\\"; // @spec A-1\n"), ["A-1"]);
        assert_eq!(cited("a.rs", "let s = br\"\\\"; // @spec A-1\n"), ["A-1"]);
        assert_eq!(cited("a.rs", "let q = '\\\"'; // @spec A-1\n"), ["A-1"]);
        // An inline triple-quoted string, then a comment.
        assert_eq!(cited("a.py", "x = \"\"\"ab\"\"\" # @spec A-1\n"), ["A-1"]);
        // A JavaScript template carried to the next line reads `${…}`; a Go
        // raw string does not.
        let js = "const s = `a\n${ '`' } still template` // @spec A-1\n";
        assert_eq!(cited("a.js", js), ["A-1"]);
        let go = "s := `line\n${ ` // @spec A-1\n";
        assert_eq!(cited("a.go", go), ["A-1"]);
    }

    #[test]
    fn at_spec_inside_a_code_span_in_a_comment_is_prose() {
        assert_eq!(
            cited("a.rs", "/// the author writes `@spec A-001, A-002`."),
            Vec::<String>::new()
        );
        assert_eq!(
            cited("a.py", "# e.g. ``@spec A-001`` cites A-001"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn citations_outside_code_spans_still_count() {
        assert_eq!(cited("a.rs", "// @spec A-001 — see `docs`"), ["A-001"]);
        assert_eq!(cited("a.rs", "// `x` then @spec A-002"), ["A-002"]);
        assert_eq!(cited("a.rs", "// unclosed ` @spec A-003"), ["A-003"]);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod multi_line_tests {
    use super::*;

    fn cited(path: &str, text: &str) -> Vec<(usize, String)> {
        find_citations_in_text(Path::new(path), text)
            .into_iter()
            .map(|c| (c.line, c.id.to_string()))
            .collect()
    }

    // @spec CORE-018
    #[test]
    fn a_string_that_spans_lines_cites_nothing() {
        let cases = [
            (
                "a.rs",
                "let s = \"\\\nfn one() {}\n// @spec A-001\n\";\n// @spec A-002\n",
            ),
            (
                "a.rs",
                "let s = r#\"\n// @spec A-001\n\"#;\n// @spec A-002\n",
            ),
            (
                "a.kt",
                "val s = \"\"\"\n    // @spec A-001 \"quoted\"\n\"\"\"\n// @spec A-002\n",
            ),
            ("a.py", "DOC = '''\n# @spec A-001\n'''\n# @spec A-002\n"),
            ("a.go", "var s = `\n// @spec A-001\n`\n// @spec A-002\n"),
            ("a.ts", "const s = `\n// @spec A-001\n`;\n// @spec A-002\n"),
            ("a.sh", "msg=\"line one\n# @spec A-001\n\"\n# @spec A-002\n"),
        ];
        for (path, text) in cases {
            let last = text.lines().count() - 1;
            assert_eq!(
                cited(path, text),
                [(last, "A-002".to_owned())],
                "{path}: {text:?}"
            );
        }
    }

    #[test]
    fn a_single_quote_does_not_carry_to_the_next_line() {
        // An apostrophe in a heredoc, or in unmarked block-comment prose,
        // would otherwise hide every citation after it.
        assert_eq!(
            cited("a.sh", "cat <<EOF\nit's here\nEOF\n# @spec A-001\n"),
            [(3, "A-001".to_owned())]
        );
        assert_eq!(
            cited("a.py", "x = 1  # don't\n# @spec A-001\n"),
            [(1, "A-001".to_owned())]
        );
    }

    #[test]
    fn a_double_quote_carries_only_where_such_strings_span_lines() {
        // A JavaScript regex literal with a lone quote is not a string.
        assert_eq!(
            cited(
                "a.test.js",
                "assert.equal(/<p class=\"x/.test(p));\n// @spec A-001\n"
            ),
            [(1, "A-001".to_owned())]
        );
        assert_eq!(
            cited("a.go", "s := \"unterminated\n// @spec A-001\n"),
            [(1, "A-001".to_owned())]
        );
        // Not a regex: only the quote table keeps this from carrying.
        assert_eq!(
            cited("a.js", "const s = \"oops;\n// @spec A-001\n"),
            [(1, "A-001".to_owned())]
        );
    }

    #[test]
    fn multi_line_quotes_per_language() {
        let carries = [
            ("rs", "s = \"a\n// @spec A-001\n\"\n"),
            ("py", "s = \"a\n# @spec A-001\n\"\n"),
            ("php", "s = \"a\n// @spec A-001\n\"\n"),
            ("clj", "s = \"a\n; @spec A-001\n\"\n"),
            ("go", "s = `a\n// @spec A-001\n`\n"),
            ("ts", "s = `a\n// @spec A-001\n`\n"),
        ];
        for (ext, text) in carries {
            assert_eq!(cited(&format!("a.{ext}"), text), [], "{ext}");
        }
        let ends_with_line = [
            ("java", "//"),
            ("cs", "//"),
            ("cpp", "//"),
            ("zig", "//"),
            ("tf", "#"),
            ("sql", "--"),
            ("lua", "--"),
            ("hs", "--"),
        ];
        for (ext, opener) in ends_with_line {
            let text = format!("s = \"a\n{opener} @spec A-001\n");
            assert_eq!(
                cited(&format!("a.{ext}"), &text),
                [(1, "A-001".to_owned())],
                "{ext}"
            );
        }
    }

    #[test]
    fn a_backtick_carries_only_in_go_and_javascript() {
        assert_eq!(
            cited("a.kt", "val `x = 1\n// @spec A-001\n"),
            [(1, "A-001".to_owned())]
        );
        assert_eq!(
            cited(
                "a.java",
                "int x = 1; // ok\nchar c = 0; ` \n// @spec A-001\n"
            ),
            [(2, "A-001".to_owned())]
        );
        assert_eq!(cited("a.go", "s := `x\n// @spec A-001\n"), []);
    }

    #[test]
    fn csharp_verbatim_and_cpp_raw_strings_span_lines() {
        let cases = [
            (
                "a.cs",
                "var src = @\"\n// @spec A-001\n\";\n// @spec A-002\n",
            ),
            (
                "a.cs",
                "var src = $@\"a \"\"q\"\" \\\n// @spec A-001\n\";\n// @spec A-002\n",
            ),
            (
                "a.cpp",
                "auto s = R\"(\n// @spec A-001\n)\";\n// @spec A-002\n",
            ),
            (
                "a.hpp",
                "auto s = u8R\"x(\n)\"\n// @spec A-001\n)x\";\n// @spec A-002\n",
            ),
        ];
        for (path, text) in cases {
            let last = text.lines().count() - 1;
            assert_eq!(
                cited(path, text),
                [(last, "A-002".to_owned())],
                "{path}: {text:?}"
            );
        }
        // Not a raw string: the `R` ends an identifier, and `@` alone is code.
        assert_eq!(
            cited("a.cpp", "FOOR\"(\";\n// @spec A-001\n"),
            [(1, "A-001".to_owned())]
        );
        assert_eq!(
            cited("a.cs", "var @class = 1; // ok\n// @spec A-001\n"),
            [(1, "A-001".to_owned())]
        );
    }

    #[test]
    fn a_docstring_keeps_its_comment_lines_and_a_fixture_string_does_not() {
        let text = "\"\"\"Module doc.\n\n# @spec A-001\n\"\"\"\nFIXTURE = \"\"\"\n# @spec A-002\n\"\"\"\ndef f():\n    \"\"\"Doc; don't panic.\n\n    # @spec A-003\n    \"\"\"\n# @spec A-004\n";
        let ids: Vec<String> = cited("a.py", text).into_iter().map(|c| c.1).collect();
        assert_eq!(ids, ["A-001", "A-003", "A-004"]);
    }

    #[test]
    fn a_triple_quote_is_a_docstring_by_its_line_start_alone() {
        // Passed on the same line: a string.
        let same_line = "write(\"\"\"\n# @spec A-001\n\"\"\")\n";
        assert_eq!(cited("a.py", same_line), Vec::<(usize, String)>::new());
        // Passed on a line of its own, as black formats it: read as a
        // docstring, since statement position is not tracked.
        let own_line = "write(\n    \"\"\"\n# @spec A-004\n\"\"\"\n)\n";
        assert_eq!(cited("a.py", own_line), [(2, "A-004".to_owned())]);
    }

    #[test]
    fn regex_literals_with_quotes_or_backticks_are_not_strings() {
        let text = "const A = /^\\s*`?\\[x\\]`?/;\nif (/^(```|~~~)/.test(l)) n = a / b / c;\n// @spec A-001\nconst s = x.replace(/\"/g, \"'\");\n// @spec A-002\n";
        let ids: Vec<String> = cited("a.js", text).into_iter().map(|c| c.1).collect();
        assert_eq!(ids, ["A-001", "A-002"]);
    }

    #[test]
    fn template_interpolations_with_quotes_and_nested_templates_close() {
        let text = "return `'${v.replaceAll(\"'\", `'\\\\''`)}'`;\n// @spec A-001\nconst t = `a ${`b ${c}`} d\n// @spec A-002\n`;\n// @spec A-003\n";
        let ids: Vec<String> = cited("a.ts", text).into_iter().map(|c| c.1).collect();
        assert_eq!(ids, ["A-001", "A-003"]);
    }

    #[test]
    fn a_jsx_closing_tag_does_not_open_a_regex() {
        let text =
            "const el = <b>x</b>; // @spec A-001\nconst l = <li>A</li>{/* @spec A-002 */};\n";
        let ids: Vec<String> = cited("a.tsx", text).into_iter().map(|c| c.1).collect();
        assert_eq!(ids, ["A-001", "A-002"]);
    }

    #[test]
    fn a_slash_after_an_operand_is_a_division() {
        let ids: Vec<String> = cited("a.js", "x = a / b + \"'\"; // @spec A-001\n")
            .into_iter()
            .map(|c| c.1)
            .collect();
        assert_eq!(ids, ["A-001"]);
    }

    #[test]
    fn a_nested_template_in_a_multi_line_interpolation_closes() {
        let text = "const t = html`<ul>${items.map(i => html`\n  <li>${i}</li>\n`)}</ul>`;\n// @spec A-003\n";
        assert_eq!(cited("a.ts", text), [(3, "A-003".to_owned())]);
    }

    #[test]
    fn a_raw_docstring_keeps_its_comment_lines() {
        let text = "def f():\n    r\"\"\"Doc.\n\n    # @spec A-005\n    \"\"\"\n";
        assert_eq!(cited("a.py", text), [(3, "A-005".to_owned())]);
    }

    #[test]
    fn a_block_comment_that_spans_lines_is_comment_throughout() {
        assert_eq!(
            cited(
                "a.ts",
                "/*\n  don't forget\n  @spec A-001\n*/ const s = `\n// @spec A-002\n`;\n// @spec A-003\n"
            ),
            [(2, "A-001".to_owned()), (6, "A-003".to_owned())]
        );
    }

    #[test]
    fn a_backslash_quote_in_code_opens_no_string() {
        for (path, text) in [
            ("a.sh", "echo \\\"hi\\\"\n# @spec A-001\n"),
            ("a.sh", "sed -e s/\\\"//g\n# @spec A-001\n"),
            ("a.clj", "(= c \\\")\n; @spec A-001\n"),
        ] {
            assert_eq!(
                cited(path, text),
                [(1, "A-001".to_owned())],
                "{path}: {text:?}"
            );
        }
    }

    #[test]
    fn code_after_a_carried_block_comment_closes_is_code() {
        assert_eq!(cited("a.ts", "/*\n*/ const s = \"// @spec A-001\";\n"), []);
        assert_eq!(
            cited("a.ts", "/*\n @spec A-001 */ f(); // @spec A-002\n"),
            [(1, "A-001".to_owned()), (1, "A-002".to_owned())]
        );
    }

    #[test]
    fn code_after_a_block_comment_closed_on_its_line_is_code() {
        assert_eq!(
            cited("a.ts", "/* note */ const s = \"// @spec A-001\";\n"),
            []
        );
        assert_eq!(cited("a.rs", "/* x */ let s = \"@spec A-001\";\n"), []);
        assert_eq!(
            cited(
                "a.ts",
                "/* @spec A-001 */ f(\"@spec A-002\"); // @spec A-003\n"
            ),
            [(0, "A-001".to_owned()), (0, "A-003".to_owned())]
        );
    }

    #[test]
    fn many_block_comments_on_one_line_scan_without_recursion() {
        let text = format!("{}\n// @spec A-001\n", "/**/".repeat(200_000));
        assert_eq!(cited("a.ts", &text), [(1, "A-001".to_owned())]);
    }

    #[test]
    fn a_string_opened_after_a_closed_block_comment_carries() {
        assert_eq!(
            cited(
                "a.rs",
                "/* x */ let s = \"\n// @spec A-001\n\";\n// @spec A-002\n"
            ),
            [(3, "A-002".to_owned())]
        );
    }

    #[test]
    fn closed_strings_and_comments_leave_the_next_line_alone() {
        let text =
            "let a = \"x\"; let b = r#\"y\"#; /* z */\n// @spec A-001\nval c = \"\"\"q\"\"\"\n";
        assert_eq!(cited("a.rs", text), [(1, "A-001".to_owned())]);
        assert_eq!(
            cited("a.kt", "val c = \"\"\"q\"\"\"\n// @spec A-001\n"),
            [(1, "A-001".to_owned())]
        );
    }

    fn dropped(path: &str, text: &str) -> Vec<(usize, String, DropReason)> {
        find_dropped_citations(Path::new(path), text)
            .into_iter()
            .map(|d| {
                let line = text.lines().nth(d.line).unwrap();
                (d.line, line[d.byte_range].to_owned(), d.reason)
            })
            .collect()
    }

    #[test]
    fn an_at_spec_hidden_by_a_stray_backtick_is_reported() {
        let text = "// don't use ` here; @spec A-1, A-2 (see `x`)\n";
        assert_eq!(cited("a.rs", text), Vec::<(usize, String)>::new());
        assert_eq!(
            dropped("a.rs", text),
            [(0, "@spec A-1, A-2".to_owned(), DropReason::StrayCodeSpan)]
        );
    }

    #[test]
    fn an_at_spec_example_in_a_code_span_is_not_reported() {
        for text in [
            "/// write `@spec AUTH-001` above the test\n",
            "/// e.g. `// @spec AUTH-001, AUTH-002`\n",
            "s = \"` x @spec A-1 `\"\n",
            "// @spec A-1 and `code`\n",
        ] {
            assert_eq!(
                dropped("a.rs", text),
                Vec::<(usize, String, DropReason)>::new(),
                "{text}"
            );
        }
        assert_eq!(
            dropped("notes.md", "` x @spec A-1 `\n"),
            Vec::<(usize, String, DropReason)>::new()
        );
    }

    #[test]
    fn skipped_and_list_ending_spec_ids_elements_are_reported() {
        let text = "{\"spec_ids\": [\"A-1\", \"todo\", \"a-2\",\n  7, \"B-2\"]}\n";
        assert_eq!(
            dropped("evals.json", text),
            [
                (0, "\"todo\"".to_owned(), DropReason::InvalidSpecIdsEntry),
                (0, "\"a-2\"".to_owned(), DropReason::InvalidSpecIdsEntry),
                (1, "7".to_owned(), DropReason::SpecIdsListEnded),
            ]
        );
        assert_eq!(
            dropped("evals.json", "{\"spec_ids\": [\"A-1\", \"B-2\"]}"),
            Vec::<(usize, String, DropReason)>::new()
        );
        assert_eq!(
            dropped("evals.json", "{\"spec_ids\": []}"),
            Vec::<(usize, String, DropReason)>::new()
        );
    }
}
