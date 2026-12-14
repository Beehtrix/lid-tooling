//! A reference model of the LID format and of a subset of the checks.
//!
//! Written from `docs/project-layout.md` (grammar) and `docs/checks.md`
//! (rules). It must not use `lid_core::parse`: its value as an oracle comes
//! from being a second, independent reading of the same documents.
//!
//! Scope, which the differential test compares:
//! `lld-decisions`, `spec-id-format`, `coverage`, `reverse-orphan`,
//! `spec-status-counts`, `dag` and `path-coherent-prefix`. Arrow-doc `### Tests` / `### Code`
//! declarations and `.ignore` files are outside it; the generator writes
//! neither. Both layouts are modelled (project-layout.md §Schema versions):
//! version 2's `docs/intent/` tree and version 1's flat `docs/specs/` and
//! `docs/llds/`, plus the files arrow docs list under `### EARS` / `### LLD`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use crate::norm::Norm;

pub const MODEL_CHECKS: [&str; 7] = [
    "lld-decisions",
    "spec-id-format",
    "coverage",
    "reverse-orphan",
    "spec-status-counts",
    "dag",
    "path-coherent-prefix",
];

// project-layout.md §Spec lines: the marker bare or in backticks.
static SPEC_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^- (?:\[([ xD])\]|`\[([ xD])\]`) \*\*([^*]+)\*\*: (.+)$").unwrap()
});
// project-layout.md §Spec IDs
static SPEC_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Z][A-Z0-9]*(?:-[A-Z0-9]+)+$").unwrap());
// project-layout.md §`@spec` in comments: an ID with punctuation glued to it
// (`A-1:`, `A-1.`, `A-1)`) is cited, and the punctuation ends the list.
static SPEC_ID_THEN_PUNCT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([A-Z][A-Z0-9]*(?:-[A-Z0-9]+)+)\W").unwrap());
/// A line "clearly meant as a spec" (project-layout.md §Spec lines): any
/// bullet, any one-character marker, then a bold run (the colon inside or
/// outside it; group 1) or an ID without the bold.
static NEAR_MISS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*[-*+]\s*\[.\]\s*(?:\*\*([^*]+)\*\*|([A-Z][A-Z0-9]*(?:-[A-Z0-9]+)+):)").unwrap()
});

pub fn is_spec_id(s: &str) -> bool {
    SPEC_ID.is_match(s) && s.chars().any(|c| c.is_ascii_digit())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Implemented,
    Open,
    Deferred,
}

#[derive(Debug, Clone)]
pub struct Spec {
    pub id: String,
    pub status: Status,
    pub file: String,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct SpecFile {
    pub rel: String,
    pub declared: Option<String>,
    pub derived: String,
    pub specs: Vec<Spec>,
    pub malformed: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Test,
    Code,
    Other,
}

#[derive(Debug, Clone)]
pub struct Citation {
    pub id: String,
    pub file: String,
    pub line: usize,
    pub kind: Kind,
}

#[derive(Debug, Default)]
pub struct Model {
    pub spec_files: Vec<SpecFile>,
    pub citations: Vec<Citation>,
    pub blocks: Vec<(String, String)>,
    pub segments: BTreeSet<String>,
    /// Root-relative paths of every design doc: `*-design.md` under
    /// `docs/intent/`, or for schema 1 the flat layout's.
    pub design_docs: Vec<String>,
    /// Segment → its arrow doc, root-relative (`docs/arrows/<detail>`).
    pub details: BTreeMap<String, String>,
    /// `(upstream, dependent)`: from `blocks`, `children`, and `blockedBy` reversed.
    pub depends: Vec<(String, String)>,
    /// Per design doc: `(root-relative path, table present, rows, inferred rows)`
    /// of its `## Decisions & Alternatives` section.
    pub decisions: Vec<(String, bool, usize, usize)>,
    /// Root-relative paths of `*.md` files in `docs/intent/**/decisions/`.
    pub decision_files: Vec<String>,
    /// Folder (root-relative) → `prefix:` declared in a design doc there.
    pub design_prefixes: BTreeMap<String, Vec<String>>,
    /// `schema_version`: 1 is the flat layout, 2 the `docs/intent/` tree.
    pub schema: u64,
    /// Segment → the spec and design files its arrow doc lists, which in
    /// schema 1 are how a file finds its segment.
    pub listed: BTreeMap<String, Vec<String>>,
}

/// The section a references-table row is about, from the words of its first
/// column (project-layout.md §Arrow docs): `HLD`, `high-level`/`high level`;
/// `LLD`, `design`; `EARS`, `spec…`; `test…`, `eval…`; `code`, `source`,
/// `src`. A label naming two sections, or none, names none.
fn table_row_section(label: &str) -> Option<&'static str> {
    let label = label
        .to_lowercase()
        .replace("high-level design", "hld")
        .replace("high level design", "hld")
        .replace("high-level", "hld")
        .replace("high level", "hld");
    let words: Vec<&str> = label
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let named: Vec<&'static str> = [
        ("HLD", &["hld"][..]),
        ("LLD", &["lld", "design"]),
        ("EARS", &["ears", "spec"]),
        ("Tests", &["test", "eval"]),
        ("Code", &["code", "source", "src"]),
    ]
    .into_iter()
    .filter(|(_, keys)| words.iter().any(|w| keys.iter().any(|k| w.starts_with(k))))
    .map(|(section, _)| section)
    .collect();
    match named[..] {
        [one] => Some(one),
        _ => None,
    }
}

/// A path as an arrow doc's references give it: it has a `/` or a known
/// file extension.
fn looks_like_path(path: &str) -> bool {
    path.contains('/')
        || Path::new(path).extension().is_some_and(|e| {
            [
                "md", "yaml", "yml", "rs", "ts", "tsx", "py", "go", "java", "scala",
            ]
            .contains(&e.to_string_lossy().as_ref())
        })
}

/// The section and paths of one references-table row (`| LLD | `x.md` |`):
/// each code span in a column after the first, except one right after the
/// word "pending". A separator row names no section.
fn table_row_refs(line: &str) -> Option<(&'static str, Vec<String>)> {
    let inner = line.trim().strip_prefix('|')?;
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    let mut cells = inner.split('|');
    let section = table_row_section(&cells.next()?.replace('`', ""))?;
    let mut paths = Vec::new();
    for cell in cells {
        // Odd pieces of a `-split are code spans, even ones the text between.
        let pieces: Vec<&str> = cell.split('`').collect();
        for (k, span) in pieces.iter().enumerate().skip(1).step_by(2) {
            if k + 1 >= pieces.len() {
                break; // an unclosed backtick
            }
            let pending = pieces[k - 1]
                .split(|c: char| !c.is_alphanumeric())
                .rfind(|w| !w.is_empty())
                .is_some_and(|w| w.eq_ignore_ascii_case("pending"));
            let path = span.trim();
            if !pending && looks_like_path(path) {
                paths.push(path.to_owned());
            }
        }
    }
    Some((section, paths))
}

/// The cells of a `|`-led line, outer pipes dropped.
fn table_cells(line: &str) -> Vec<&str> {
    let inner = line.trim().strip_prefix('|').unwrap_or(line.trim());
    inner
        .strip_suffix('|')
        .unwrap_or(inner)
        .split('|')
        .collect()
}

/// A table's delimiter row (`|---|:--:|`) with `cells` columns: only a
/// header line followed by one makes a GFM table.
fn is_delimiter_row(line: &str, cells: usize) -> bool {
    let row = table_cells(line);
    row.len() == cells
        && row.iter().all(|c| {
            let c = c.trim();
            let c = c.strip_prefix(':').unwrap_or(c);
            let c = c.strip_suffix(':').unwrap_or(c);
            !c.is_empty() && c.chars().all(|ch| ch == '-')
        })
}

/// The fence a line opens or closes (` ``` `, `~~~`, or longer).
fn fence(line: &str) -> Option<&str> {
    let t = line.trim_start();
    let ch = t.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let run = &t[..t.len() - t.trim_start_matches(ch).len()];
    (run.len() >= 3).then_some(run)
}

/// The paths an arrow doc lists under `### EARS` and `### LLD` in its
/// `## References`, or gives in a table there on an `EARS` or `LLD` row
/// (project-layout.md §Arrow docs), root-relative.
fn arrow_refs(text: &str) -> (Vec<String>, Vec<String>) {
    let (mut ears, mut lld) = (Vec::new(), Vec::new());
    let mut add = |sec: &str, path: &str| {
        let list = if sec == "EARS" { &mut ears } else { &mut lld };
        // A path both listed and tabled is one reference.
        if !list.iter().any(|p| p == path) {
            list.push(path.to_owned());
        }
    };
    let mut in_refs = false;
    let mut section: Option<&str> = None;
    // Under a `###` that names no one section: its tables are not read.
    let mut unknown = false;
    // The open fence, if any: its lines are code, not Markdown.
    let mut open_fence: Option<&str> = None;
    // A `|` line that becomes a table's header if a delimiter row follows.
    let mut header: Option<&str> = None;
    let mut in_table = false;
    for line in text.lines() {
        if let Some(open) = open_fence {
            let closes = fence(line)
                .is_some_and(|f| f.starts_with(open) && line.trim()[f.len()..].trim().is_empty());
            if closes {
                open_fence = None;
            }
            continue;
        }
        if let Some(f) = fence(line) {
            open_fence = Some(f);
            (header, in_table) = (None, false);
            continue;
        }
        if !line.trim_start().starts_with('|') {
            (header, in_table) = (None, false);
        }
        if let Some(h) = line.strip_prefix("## ") {
            in_refs = h.trim() == "References";
            section = None;
            unknown = false;
            continue;
        }
        if let Some(h) = line.strip_prefix("### ") {
            let words: Vec<&str> = h.split_whitespace().collect();
            let named = |w: &&&str| ["HLD", "LLD", "EARS", "Tests", "Code"].contains(*w);
            let one = words.iter().filter(named).count() == 1;
            unknown = !(one && words.first().is_some_and(|f| named(&f)));
            section = match words.first() {
                Some(&first) if in_refs && one => {
                    Some(first).filter(|f| *f == "EARS" || *f == "LLD")
                }
                _ => None,
            };
            continue;
        }
        if line.starts_with('#') {
            section = None;
            continue;
        }
        if in_refs && !unknown && line.trim_start().starts_with('|') {
            let rows = if in_table {
                vec![line]
            } else if let Some(h) = header.filter(|h| is_delimiter_row(line, table_cells(h).len()))
            {
                in_table = true;
                vec![h]
            } else {
                header = Some(line);
                vec![]
            };
            for row in rows {
                if let Some((sec, paths)) = table_row_refs(row)
                    && (sec == "EARS" || sec == "LLD")
                {
                    for p in paths {
                        add(sec, &p);
                    }
                }
            }
            continue;
        }
        // A sub-bullet is a bullet of its own.
        let item = line.trim_start();
        let (Some(sec), Some(bullet)) = (
            section,
            item.strip_prefix("- ").or_else(|| item.strip_prefix("* ")),
        ) else {
            continue;
        };
        // The first code span, else the text before `§`, `—`, `–` or `;`,
        // less a note after the path (`docs/x.md (the design)`).
        let path = match bullet.split('`').nth(1) {
            Some(span) if bullet.contains('`') => span.trim(),
            _ => bullet
                .split(['§', '—', '–', ';'])
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .next()
                .unwrap_or_default(),
        };
        if looks_like_path(path) {
            add(sec, path);
        }
    }
    (ears, lld)
}

type Listed = BTreeMap<String, Vec<String>>;

/// Per segment, the files its arrow doc (its `detail:`) lists under EARS
/// and under LLD.
fn listed_by_segment(root: &Path, index: &serde_yaml_ng::Value) -> (Listed, Listed) {
    let mut seg_ears = Listed::new();
    let mut seg_lld = Listed::new();
    if let Some(arrows) = index.get("arrows").and_then(|a| a.as_mapping()) {
        for (k, v) in arrows {
            let (Some(id), Some(detail)) = (k.as_str(), v.get("detail").and_then(|d| d.as_str()))
            else {
                continue;
            };
            let text =
                fs::read_to_string(root.join("docs/arrows").join(detail)).unwrap_or_default();
            let (e, l) = arrow_refs(&text);
            seg_ears.insert(id.to_owned(), e);
            seg_lld.insert(id.to_owned(), l);
        }
    }
    (seg_ears, seg_lld)
}

fn is_readme(name: &str) -> bool {
    name.eq_ignore_ascii_case("README.md")
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        // project-layout.md §Ignore rules: hidden files are never scanned.
        if name.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn rel_of(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

/// Line indices (0-based) hidden by closed fences and closed HTML comments.
fn hidden_lines(lines: &[&str]) -> BTreeSet<usize> {
    let mut hidden = BTreeSet::new();
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim_start();
        let fence = ["```", "~~~"].into_iter().find(|f| t.starts_with(f));
        if let Some(f) = fence {
            if let Some(end) = (i + 1..lines.len()).find(|&j| lines[j].trim_start().starts_with(f))
            {
                hidden.extend(i..=end);
                i = end + 1;
                continue;
            }
        } else if let Some(pos) = lines[i].find("<!--") {
            let rest = &lines[i][pos + 4..];
            if rest.contains("-->") {
                hidden.insert(i);
            } else if let Some(end) = (i + 1..lines.len()).find(|&j| lines[j].contains("-->")) {
                hidden.extend(i..=end);
                i = end + 1;
                continue;
            }
        }
        i += 1;
    }
    hidden
}

fn parse_spec_file(root: &Path, path: &Path) -> SpecFile {
    let text = fs::read_to_string(path).unwrap_or_default();
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let lines: Vec<&str> = text.lines().collect();
    let mut declared = None;
    let mut body_start = 0;
    let mut bad_next = None;
    if lines.first().map(|l| l.trim_end()) == Some("---")
        && let Some(end) = (1..lines.len()).find(|&j| lines[j].trim_end() == "---")
    {
        for l in &lines[1..end] {
            if let Some(v) = l.strip_prefix("prefix:") {
                declared = Some(v.trim().to_owned());
            }
        }
        // §Spec IDs: the last `next:`, when not blank, must be a whole number.
        if let Some((i, v)) = (1..end)
            .rev()
            .find_map(|i| Some((i, lines[i].strip_prefix("next:")?.trim())))
            && !v.is_empty()
            && v.parse::<u64>().is_err()
        {
            bad_next = Some(i + 1);
        }
        body_start = end + 1;
    }
    let rel = rel_of(root, path);
    let dir = Path::new(&rel).parent().unwrap();
    // §Prefix: the folder names under `docs/intent/`; none elsewhere.
    let derived = dir
        .strip_prefix("docs/intent")
        .map(|d| d.to_string_lossy().to_uppercase().replace('/', "-"))
        .unwrap_or_default();
    let hidden = hidden_lines(&lines);
    let mut specs = Vec::new();
    let mut malformed: Vec<usize> = bad_next.into_iter().collect();
    for (i, raw) in lines.iter().enumerate().skip(body_start) {
        if hidden.contains(&i) {
            continue;
        }
        let line = raw.trim_end_matches('\r');
        if let Some(c) = SPEC_LINE.captures(line) {
            let id = &c[3];
            if is_spec_id(id) {
                let marker = c.get(1).or_else(|| c.get(2)).map_or("", |m| m.as_str());
                let status = match marker {
                    "x" => Status::Implemented,
                    "D" => Status::Deferred,
                    _ => Status::Open,
                };
                specs.push(Spec {
                    id: id.to_owned(),
                    status,
                    file: rel.clone(),
                    line: i + 1,
                });
                continue;
            }
        }
        // §Spec lines: a label is a meant spec only when it is all upper or
        // all lower case and ends in an all-digit segment or starts with the
        // file's prefix (declared, or from its folders) and a hyphen.
        let meant = NEAR_MISS.captures(line).is_some_and(|c| {
            let label = c.get(1).or_else(|| c.get(2)).map_or("", |m| m.as_str());
            // `**CORE-040:**` and `** CORE-040 **` carry the same label.
            let label = label.trim();
            let label = label.strip_suffix(':').unwrap_or(label).trim();
            let one_case = label == label.to_uppercase() || label == label.to_lowercase();
            let tail = label.rsplit('-').next().unwrap_or("");
            let numeric_tail = !tail.is_empty() && tail.chars().all(|ch| ch.is_ascii_digit());
            let upper = label.to_uppercase();
            let own_prefix = [declared.as_deref().unwrap_or(""), derived.as_str()]
                .iter()
                .any(|p| !p.is_empty() && upper.starts_with(&format!("{}-", p.to_uppercase())));
            one_case && (numeric_tail || own_prefix)
        });
        if meant {
            malformed.push(i + 1);
        }
    }
    SpecFile {
        rel,
        declared,
        derived,
        specs,
        malformed,
    }
}

/// project-layout.md §Which files count as tests and code (conventions only).
pub fn classify(rel: &str) -> Kind {
    let p = Path::new(rel);
    let name = p.file_name().unwrap().to_string_lossy().into_owned();
    let ext = p
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dirs: Vec<String> = p
        .parent()
        .map(|d| {
            d.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    let in_test_dir = dirs
        .iter()
        .any(|d| d == "tests" || d == "test" || d == "evals");
    let test_name = name.contains(".test.")
        || name.contains(".spec.")
        || name.contains("_test.")
        || name.starts_with("test_");
    if matches!(ext.as_str(), "md" | "yaml" | "yml") {
        let yaml_in_evals = ext != "md" && dirs.iter().any(|d| d == "evals");
        return if yaml_in_evals {
            Kind::Test
        } else {
            Kind::Other
        };
    }
    if in_test_dir || test_name {
        return Kind::Test;
    }
    if comment_style(&ext).is_some() {
        Kind::Code
    } else {
        Kind::Other
    }
}

/// Line-comment openers and string delimiters per extension, for the
/// extensions the generator writes plus a few neighbours.
fn comment_style(ext: &str) -> Option<(&'static [&'static str], &'static [char])> {
    match ext {
        "rs" | "go" | "java" | "scala" | "c" | "cpp" | "kt" | "swift" => Some((&["//"], &['"'])),
        // The JavaScript family: `'` delimits strings too. Template literals
        // and regex literals are not modelled.
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => {
            Some((&["//"], &['"', '\'']))
        }
        "py" | "rb" | "sh" | "bash" | "zsh" => Some((&["#"], &['"', '\''])),
        "sql" | "lua" | "hs" => Some((&["--"], &['\''])),
        _ => None,
    }
}

/// Length in bytes of the Rust char literal `rest` starts with (`'x'`,
/// `'\''`, `'\u{41}'`), or `None` when its `'` is a lifetime or label.
fn char_literal_len(rest: &str) -> Option<usize> {
    let body = rest.strip_prefix('\'')?;
    if let Some(escape) = body.strip_prefix('\\') {
        // The escaped character, then up to the closing quote.
        let first = escape.chars().next()?;
        let end = escape[first.len_utf8()..].find('\'')?;
        return Some(2 + first.len_utf8() + end + 1);
    }
    let c = body.chars().next().filter(|c| *c != '\'')?;
    body[c.len_utf8()..]
        .starts_with('\'')
        .then(|| c.len_utf8() + 2)
}

/// Byte offset where a line comment starts outside any string literal.
/// `open` is a `"` string left open by the line before; it is updated to
/// the one this line leaves open. A `'` string ends with its line. With
/// `char_lits` (Rust), a char literal such as `'"'` is skipped whole.
fn comment_start(
    line: &str,
    openers: &[&str],
    quotes: &[char],
    char_lits: bool,
    open: &mut bool,
) -> Option<usize> {
    let mut in_str: Option<char> = open.then_some('"');
    *open = false;
    let mut escaped = false;
    let mut skip_to = 0;
    for (i, ch) in line.char_indices() {
        if i < skip_to {
            continue;
        }
        if in_str.is_none()
            && char_lits
            && let Some(len) = char_literal_len(&line[i..])
        {
            skip_to = i + len;
            continue;
        }
        if let Some(q) = in_str {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                in_str = None;
            }
            continue;
        }
        if quotes.contains(&ch) {
            in_str = Some(ch);
            continue;
        }
        if openers.iter().any(|o| line[i..].starts_with(o)) {
            return Some(i);
        }
    }
    *open = in_str == Some('"');
    None
}

/// `comment` with every closed code span (a backtick run up to the next run
/// of the same length) replaced by spaces: an `@spec` there is prose.
fn blank_code_spans(comment: &str) -> String {
    let chars: Vec<char> = comment.chars().collect();
    let mut out = chars.clone();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '`' {
            i += 1;
            continue;
        }
        let run = chars[i..].iter().take_while(|c| **c == '`').count();
        let close = (i + run..chars.len()).find(|&j| {
            chars[j] == '`'
                && (j == 0 || chars[j - 1] != '`')
                && chars[j..].iter().take_while(|c| **c == '`').count() == run
        });
        match close {
            Some(j) => {
                for c in &mut out[i..j + run] {
                    *c = ' ';
                }
                i = j + run;
            }
            None => i += run,
        }
    }
    out.into_iter().collect()
}

/// IDs cited by every `@spec` in `s`.
fn ids_after_at_spec(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(pos) = rest.find("@spec") {
        let after = &rest[pos + 5..];
        rest = after;
        if !after.starts_with(char::is_whitespace) {
            continue;
        }
        for tok in after
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|t| !t.is_empty())
        {
            if SPEC_ID.is_match(tok) {
                if is_spec_id(tok) {
                    out.push(tok.to_owned());
                }
            } else if let Some(c) = SPEC_ID_THEN_PUNCT.captures(tok) {
                if is_spec_id(&c[1]) {
                    out.push(c[1].to_owned());
                }
                break;
            } else {
                break;
            }
        }
    }
    out
}

fn citations_in(rel: &str, text: &str) -> Vec<Citation> {
    let kind = classify(rel);
    let ext = Path::new(rel)
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut out = Vec::new();
    let mut push = |id: String, line: usize| {
        out.push(Citation {
            id,
            file: rel.to_owned(),
            line,
            kind,
        });
    };
    if ext == "json" {
        // project-layout.md §Citing from JSON files: strings in a `spec_ids`
        // array, each on its own line number. Only the inline form is modelled.
        for (i, line) in text.lines().enumerate() {
            if let Some(pos) = line.find("\"spec_ids\"") {
                let arr = &line[pos..];
                if let (Some(a), Some(b)) = (arr.find('['), arr.find(']')) {
                    for item in arr[a + 1..b].split(',') {
                        let id = item.trim().trim_matches('"');
                        if is_spec_id(id) {
                            push(id.to_owned(), i + 1);
                        }
                    }
                }
            }
        }
        return out;
    }
    // Only these languages' "…" strings may span lines (docs/project-layout.md).
    let carries = matches!(ext.as_str(), "rs" | "py" | "rb" | "sh" | "bash" | "zsh");
    let mut open = false;
    for (i, line) in text.lines().enumerate() {
        if !carries {
            open = false;
        }
        let scope: String = match comment_style(&ext) {
            Some((openers, quotes)) => {
                match comment_start(line, openers, quotes, ext == "rs", &mut open) {
                    Some(at) => blank_code_spans(&line[at..]),
                    None => continue,
                }
            }
            None => line.to_owned(),
        };
        for id in ids_after_at_spec(&scope) {
            push(id, i + 1);
        }
    }
    out
}

impl Model {
    pub fn load(root: &Path) -> Self {
        let mut files = Vec::new();
        walk(root, &mut files);
        let index: serde_yaml_ng::Value = serde_yaml_ng::from_str(
            &fs::read_to_string(root.join("docs/arrows/index.yaml")).unwrap(),
        )
        .unwrap();
        let mut m = Model {
            schema: index
                .get("schema_version")
                .and_then(serde_yaml_ng::Value::as_u64)
                .unwrap_or(2),
            ..Model::default()
        };
        let (seg_ears, seg_lld) = listed_by_segment(root, &index);
        for (seg, files) in seg_ears.iter().chain(&seg_lld) {
            m.listed
                .entry(seg.clone())
                .or_default()
                .extend(files.iter().cloned());
        }
        let ears: BTreeSet<&String> = seg_ears.values().flatten().collect();
        let lld: BTreeSet<&String> = seg_lld.values().flatten().collect();
        for p in &files {
            let rel = rel_of(root, p);
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let lid_artifact_ok = !is_readme(&name) && !name.starts_with('_');
            let md = Path::new(&name).extension().is_some_and(|e| e == "md");
            // §Schema 1 projects: every Markdown file under docs/specs/ and
            // docs/llds/, plus what arrow docs list under EARS / LLD.
            let (is_specs, is_design) = if m.schema == 1 {
                (
                    md && (rel.starts_with("docs/specs/") || ears.contains(&rel)),
                    md && (rel.starts_with("docs/llds/") || lld.contains(&rel)),
                )
            } else {
                (
                    rel.starts_with("docs/intent/") && name.ends_with("-specs.md"),
                    rel.starts_with("docs/intent/") && name.ends_with("-design.md"),
                )
            };
            if is_specs && lid_artifact_ok {
                m.spec_files.push(parse_spec_file(root, p));
            }
            if rel.starts_with("docs/intent/")
                && rel.contains("/decisions/")
                && Path::new(&name)
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("md"))
                && lid_artifact_ok
            {
                m.decision_files.push(rel.clone());
            }
            if is_design && lid_artifact_ok {
                m.design_docs.push(rel.clone());
                let (table, rows, inferred) =
                    decisions_section(&fs::read_to_string(p).unwrap_or_default());
                m.decisions.push((rel.clone(), table, rows, inferred));
                if let Some(prefix) = frontmatter_prefix(&fs::read_to_string(p).unwrap_or_default())
                {
                    let dir = Path::new(&rel)
                        .parent()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    m.design_prefixes.entry(dir).or_default().push(prefix);
                }
            }
            if rel.starts_with("docs/") && Path::new(&rel).extension().is_some_and(|e| e == "md") {
                continue; // LID documents, not tests or code.
            }
            if let Ok(text) = fs::read_to_string(p) {
                m.citations.extend(citations_in(&rel, &text));
            }
        }
        if let Some(arrows) = index.get("arrows").and_then(|a| a.as_mapping()) {
            for (k, v) in arrows {
                let id = k.as_str().unwrap().to_owned();
                let list = |key: &str| -> Vec<String> {
                    v.get(key)
                        .and_then(|b| b.as_sequence())
                        .map(|s| s.iter().map(|x| x.as_str().unwrap().to_owned()).collect())
                        .unwrap_or_default()
                };
                for b in list("blocks") {
                    m.blocks.push((id.clone(), b.clone()));
                    m.depends.push((id.clone(), b));
                }
                for c in list("children") {
                    m.depends.push((id.clone(), c));
                }
                for up in list("blockedBy") {
                    m.depends.push((up, id.clone()));
                }
                if let Some(d) = v.get("detail").and_then(|d| d.as_str()) {
                    m.details.insert(id.clone(), format!("docs/arrows/{d}"));
                }
                m.segments.insert(id);
            }
        }
        m
    }

    fn defined(&self) -> BTreeSet<&str> {
        self.spec_files
            .iter()
            .flat_map(|f| f.specs.iter().map(|s| s.id.as_str()))
            .collect()
    }

    /// Expected findings, as `(check, severity, path, line)`.
    pub fn findings(&self) -> Vec<Norm> {
        let mut out: Vec<Norm> = Vec::new();
        let mut f = |c: &str, s: &str, p: &str, l: Option<usize>| {
            out.push((c.to_owned(), s.to_owned(), Some(p.to_owned()), l));
        };
        // spec-id-format: malformed lines, duplicates, prefix mismatches.
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut all: Vec<&Spec> = self
            .spec_files
            .iter()
            .flat_map(|f| f.specs.iter())
            .collect();
        // Which occurrence is "the duplicate" is not specified in checks.md;
        // lid-core takes the later one in path-component order (`task` before
        // `task-tracker`), not string order. Calibrated; see the ledger.
        all.sort_by(|a, b| (Path::new(&a.file), a.line).cmp(&(Path::new(&b.file), b.line)));
        for s in &all {
            if !seen.insert(&s.id) {
                f("spec-id-format", "error", &s.file, Some(s.line));
            }
        }
        for sf in &self.spec_files {
            for &l in &sf.malformed {
                f("spec-id-format", "error", &sf.rel, Some(l));
            }
            if let Some(d) = &sf.declared {
                for s in &sf.specs {
                    if !s.id.starts_with(&format!("{d}-")) {
                        f("spec-id-format", "warning", &sf.rel, Some(s.line));
                    }
                }
                // path-coherent-prefix.
                // §Schema 1 projects: checks of the docs/intent/ tree find nothing.
                if self.schema != 1 && *d != sf.derived {
                    f("path-coherent-prefix", "warning", &sf.rel, None);
                }
            }
        }
        self.lld_decisions_findings(&mut f);
        self.ownership_findings(&mut f);
        // coverage, spec-status-counts
        let tested: BTreeSet<&str> = self
            .citations
            .iter()
            .filter(|c| c.kind == Kind::Test)
            .map(|c| c.id.as_str())
            .collect();
        let cited: BTreeSet<&str> = self
            .citations
            .iter()
            .filter(|c| c.kind != Kind::Other)
            .map(|c| c.id.as_str())
            .collect();
        for s in &all {
            match s.status {
                Status::Implemented if !tested.contains(s.id.as_str()) => {
                    f("coverage", "warning", &s.file, Some(s.line));
                }
                Status::Open | Status::Deferred if cited.contains(s.id.as_str()) => {
                    f("spec-status-counts", "warning", &s.file, Some(s.line));
                }
                _ => {}
            }
        }
        // reverse-orphan
        let defined = self.defined();
        for c in &self.citations {
            if c.kind != Kind::Other && !defined.contains(c.id.as_str()) {
                f("reverse-orphan", "error", &c.file, Some(c.line));
            }
        }
        // dag: one finding per self-loop and per multi-node strongly
        // connected component of `blocks`.
        for scc in sccs(&self.segments, &self.blocks) {
            let is_cycle = scc.len() > 1
                || self
                    .blocks
                    .iter()
                    .any(|(a, b)| a == &scc[0] && b == &scc[0]);
            if is_cycle {
                f("dag", "error", "docs/arrows/index.yaml", None);
            }
        }
        out
    }
}

/// Strongly connected components by mutual reachability; projects are small.
fn sccs(nodes: &BTreeSet<String>, edges: &[(String, String)]) -> Vec<Vec<String>> {
    let reach = |from: &str| {
        let mut seen = BTreeSet::new();
        let mut stack = vec![from.to_owned()];
        while let Some(n) = stack.pop() {
            for (a, b) in edges {
                if *a == n && seen.insert(b.clone()) {
                    stack.push(b.clone());
                }
            }
        }
        seen
    };
    let r: BTreeMap<&String, BTreeSet<String>> = nodes.iter().map(|n| (n, reach(n))).collect();
    let mut done = BTreeSet::new();
    let mut out = Vec::new();
    for n in nodes {
        if done.contains(n) {
            continue;
        }
        let mut comp = vec![n.clone()];
        for m in nodes {
            if m != n && r[n].contains(m) && r[m].contains(n) {
                comp.push(m.clone());
            }
        }
        done.extend(comp.iter().cloned());
        out.push(comp);
    }
    out
}

// ── Impact (features/005-lidc-impact.md) ──────────────────────────────

impl Model {
    /// The segments a specs file or design doc belongs to: in a schema-1
    /// project every segment whose arrow doc lists it, else the registered
    /// segment its `<seg>-specs.md` / `<seg>-design.md` file name names.
    fn segments_of(&self, rel: &str, suffix: &str) -> BTreeSet<String> {
        // cli.md §lidc impact: a specs or design doc touches its segment,
        // which in a schema-1 project is every segment whose arrow doc
        // lists it.
        if self.schema == 1 {
            let listing: BTreeSet<String> = self
                .listed
                .iter()
                .filter(|(_, files)| files.iter().any(|f| f == rel))
                .map(|(seg, _)| seg.clone())
                .collect();
            if !listing.is_empty() {
                return listing;
            }
            // project-layout.md §Schema 1 projects: else the segment it is
            // named after as docs/specs/<seg>.md or docs/llds/<seg>.md.
            let named: BTreeSet<String> = self
                .segments
                .iter()
                .filter(|seg| {
                    format!("docs/specs/{seg}.md") == rel || format!("docs/llds/{seg}.md") == rel
                })
                .cloned()
                .collect();
            if !named.is_empty() {
                return named;
            }
        }
        Path::new(rel)
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(suffix))
            .filter(|seg| self.segments.contains(*seg))
            .map(str::to_owned)
            .into_iter()
            .collect()
    }

    /// Expected `lidc --json impact` for root-relative `files`, written
    /// from the feature spec: a code or test file maps to the specs it
    /// cites; a specs file to the specs it defines and its segment; a design
    /// or arrow doc to its segment; a spec to the segments whose specs file
    /// defines it; then dependents one hop (or every hop) along `depends`.
    pub fn impact(&self, files: &[String], transitive: bool) -> serde_json::Value {
        let mut per_file = Vec::new();
        let mut all_specs = BTreeSet::new();
        let mut all_segs = BTreeSet::new();
        let mut unmapped = Vec::new();
        for f in files {
            let mut specs: BTreeSet<String> = self
                .citations
                .iter()
                .filter(|c| c.kind != Kind::Other && c.file == *f)
                .map(|c| c.id.clone())
                .collect();
            let mut segs = BTreeSet::new();
            for sf in self.spec_files.iter().filter(|sf| sf.rel == *f) {
                specs.extend(sf.specs.iter().map(|s| s.id.clone()));
                segs.extend(self.segments_of(&sf.rel, "-specs.md"));
            }
            if self.design_docs.contains(f) {
                segs.extend(self.segments_of(f, "-design.md"));
            }
            for (seg, detail) in &self.details {
                if detail == f {
                    segs.insert(seg.clone());
                }
            }
            for id in &specs {
                for sf in &self.spec_files {
                    if sf.specs.iter().any(|s| s.id == *id) {
                        segs.extend(self.segments_of(&sf.rel, "-specs.md"));
                    }
                }
            }
            if specs.is_empty() && segs.is_empty() {
                unmapped.push(f.clone());
                continue;
            }
            all_specs.extend(specs.iter().cloned());
            all_segs.extend(segs.iter().cloned());
            per_file.push(serde_json::json!({"path": f, "specs": specs, "segments": segs}));
        }
        let mut frontier: BTreeSet<String> = all_segs.clone();
        let mut dependents = BTreeSet::new();
        loop {
            let next: BTreeSet<String> = self
                .depends
                .iter()
                .filter(|(up, _)| frontier.contains(up))
                .map(|(_, down)| down.clone())
                .filter(|d| !all_segs.contains(d) && !dependents.contains(d))
                .collect();
            if next.is_empty() {
                break;
            }
            dependents.extend(next.iter().cloned());
            if !transitive {
                break;
            }
            frontier = next;
        }
        serde_json::json!({
            "files": per_file, "specs": all_specs, "segments": all_segs,
            "dependents": dependents, "unmapped": unmapped,
        })
    }

    /// Every file the model saw, root-relative, for impact queries.
    pub fn all_files(root: &Path) -> Vec<String> {
        let mut files = Vec::new();
        walk(root, &mut files);
        files.iter().map(|p| rel_of(root, p)).collect()
    }
}

/// The `prefix:` value of a leading `---` frontmatter block.
fn frontmatter_prefix(text: &str) -> Option<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    lines
        .take_while(|l| l.trim_end() != "---")
        .filter_map(|l| l.strip_prefix("prefix:"))
        .last()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

impl Model {
    /// docs/project-layout.md §Prefix: the specs file's `prefix:`, else the
    /// design doc's in the same folder (when exactly one), else the path.
    fn effective_prefix(&self, sf: &SpecFile) -> String {
        if let Some(d) = sf.declared.as_ref().filter(|d| !d.is_empty()) {
            return d.clone();
        }
        let dir = Path::new(&sf.rel)
            .parent()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if let Some(ps) = self.design_prefixes.get(&dir) {
            let mut ps = ps.clone();
            ps.dedup();
            if let [one] = ps.as_slice() {
                return one.clone();
            }
        }
        sf.derived.clone()
    }
}

/// `(table present, rows, inferred rows)` of the `## Decisions & Alternatives`
/// (or `and`) section: table lines start with `|`; the first is the header,
/// the second the `---` separator, the rest are rows.
fn decisions_section(text: &str) -> (bool, usize, usize) {
    let mut lines = text.lines().skip_while(|l| {
        !matches!(
            l.trim(),
            "## Decisions & Alternatives" | "## Decisions and Alternatives"
        )
    });
    if lines.next().is_none() {
        return (false, 0, 0);
    }
    let table: Vec<&str> = lines
        .take_while(|l| !l.starts_with("## "))
        .map(str::trim)
        .skip_while(|l| !l.starts_with('|'))
        .take_while(|l| l.starts_with('|'))
        .collect();
    let rows: Vec<&&str> = table.iter().skip(2).collect();
    let inferred = rows.iter().filter(|r| r.contains("[inferred]")).count();
    (table.len() >= 2, rows.len(), inferred)
}

impl Model {
    fn lld_decisions_findings(&self, f: &mut impl FnMut(&str, &str, &str, Option<usize>)) {
        // lld-decisions (docs/checks.md): no rows is a warning, or an info
        // when a header-only table is there; mostly `[inferred]` rows is an
        // info. A non-empty `decisions/` folder beside the doc exempts it.
        for (rel, table, rows, inferred) in &self.decisions {
            if *rows == 0 {
                let dir = Path::new(rel).parent().unwrap().join("decisions");
                if self
                    .decision_files
                    .iter()
                    .any(|d| Path::new(d).parent() == Some(dir.as_path()))
                {
                    continue;
                }
                f(
                    "lld-decisions",
                    if *table { "info" } else { "warning" },
                    rel,
                    None,
                );
            } else if inferred * 2 > *rows {
                f("lld-decisions", "info", rel, None);
            }
        }
    }

    fn ownership_findings(&self, f: &mut impl FnMut(&str, &str, &str, Option<usize>)) {
        // spec-id-format, ownership (docs/checks.md): an ID belongs to the
        // spec file whose effective prefix is the longest that matches it.
        let effective: Vec<String> = self
            .spec_files
            .iter()
            .map(|sf| self.effective_prefix(sf))
            .collect();
        for sf in &self.spec_files {
            for s in &sf.specs {
                if sf
                    .declared
                    .as_ref()
                    .is_some_and(|d| !s.id.starts_with(&format!("{d}-")))
                {
                    continue;
                }
                let best = effective
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| !p.is_empty() && s.id.starts_with(&format!("{p}-")))
                    .map(|(i, p)| (p.len(), i))
                    .max_by_key(|(len, _)| *len)
                    .map(|(len, _)| len);
                let Some(best) = best else { continue };
                let owners: Vec<&str> = effective
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.len() == best && s.id.starts_with(&format!("{p}-")))
                    .map(|(i, _)| self.spec_files[i].rel.as_str())
                    .collect();
                if !owners.contains(&sf.rel.as_str()) {
                    f("spec-id-format", "warning", &sf.rel, Some(s.line));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_literal_len_skips_plain_and_escaped_chars_but_not_lifetimes() {
        assert_eq!(char_literal_len("'\"' x"), Some(3));
        assert_eq!(char_literal_len("'\\'' x"), Some(4));
        assert_eq!(char_literal_len("'\\u{41}' x"), Some(8));
        assert_eq!(char_literal_len("'a>"), None);
        assert_eq!(char_literal_len("''"), None);
    }

    #[test]
    fn a_references_table_gives_ears_and_lld_rows() {
        let doc = "# a\n\n## References\n\n\
            | LLD | `docs/llds/a.md` |\n\
            |---|---|\n\
            | EARS specs | `docs/x/a-specs.md` §Specs, pending `docs/specs/b.md` |\n\
            | Design spec | `docs/notes.md` |\n\
            | Source | `src/a.rs` |\n\
            \n### EARS\n- `docs/x/a-specs.md`\n\
            \n### Notes and LLD\n| LLD | `docs/hidden.md` |\n\
            \n## Other\n| LLD | `docs/outside.md` |\n";
        let (ears, lld) = arrow_refs(doc);
        assert_eq!(ears, ["docs/x/a-specs.md"]);
        assert_eq!(lld, ["docs/llds/a.md"]);
    }

    #[test]
    fn a_pipe_line_without_a_delimiter_row_is_not_a_table() {
        let doc = "# a\n\n## References\n\n| LLD | `docs/x.md` |\n";
        assert_eq!(arrow_refs(doc), (vec![], vec![]));
    }

    #[test]
    fn a_fenced_table_is_not_read() {
        let doc = "# a\n\n## References\n\n```\n| LLD | `docs/x.md` |\n|---|---|\n```\n";
        assert_eq!(arrow_refs(doc), (vec![], vec![]));
    }

    #[test]
    fn a_table_row_label_names_exactly_one_section() {
        assert_eq!(table_row_section("High-level design"), Some("HLD"));
        assert_eq!(table_row_section("Specs"), Some("EARS"));
        assert_eq!(table_row_section("Evals"), Some("Tests"));
        assert_eq!(table_row_section("Design spec"), None);
        assert_eq!(table_row_section("---"), None);
    }

    #[test]
    fn a_lone_double_quote_does_not_carry_outside_the_spanning_languages() {
        let ids: Vec<String> = citations_in("a.go", "s := \"\n// @spec A-001\n")
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(ids, ["A-001"]);
    }
}
