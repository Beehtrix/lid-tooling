//! Stamps: a record that someone judged an implemented spec's tests to
//! check it, tied to a hash of the text that judgement covered, so the
//! `staleness` check can say when either side changed since.
//!
//! An `[x]` marker and a citing test say nothing about whether either
//! changed after someone looked at them together. `lidc stamp` records, in
//! `docs/arrows/stamps.yaml`, a hash of each spec's text and of the block of
//! every test that cites it; `staleness` recomputes the hash and warns when it
//! differs. No git history is needed.
//!
//! ```yaml
//! version: 1
//! stamps:
//!   AUTH-001:
//!     hash: 3f2a9c0d41e7b865
//!     verdict: ok
//! ```
//!
//! # The test block of a citation
//!
//! The block is the citation's line and the lines after it in the same file:
//!
//! - The first non-blank line after the citation line is the *header*; its
//!   indentation is the block's `base`.
//! - A line indented deeper than `base` belongs to the block.
//! - A line holding an `@spec` citation (as the parser finds them, so not
//!   one inside a string) at indentation `base` or less ends the block and
//!   is not included.
//! - A non-blank line indented less than `base` ends the block; it is
//!   included when it starts with a closer (`}`, `)`, `]` or the word `end`).
//! - A citation *inside a body* is one whose enclosing line (the nearest
//!   line above indented less) does not open a container (`mod`, `impl`,
//!   `class`, `object`, `describe`, `suite`, …). Its lines at `base` are
//!   statements and belong to the block, so it runs to the closer of the
//!   enclosing body.
//! - Otherwise lines at `base` (attributes, decorators, a signature) belong
//!   to the block until a line deeper than `base` has been seen; then a line
//!   at `base` that is not a closer ends it and is not included.
//! - A closer at `base` that is a `}` or `end` and closes every bracket
//!   opened on the block's lines at `base` is included and ends the block.
//!   Any other closer at `base` (`) {`, `):`, `)]` ending a multi-line
//!   signature or attribute) is included and the block goes on.
//! - The end of the file ends the block.
//!
//! So a Rust `#[test] fn … { … }` block runs to its closing brace, a Python
//! `def` to the next line back at its indentation, and a citation inside a
//! function body to the brace that closes the function.
//!
//! # The hash
//!
//! FNV-1a (64 bits, 16 hex digits) over the spec's text with whitespace
//! collapsed, then, for each test citation of the spec sorted by
//! root-relative path and block text, the path and the block with each line
//! trimmed and blank lines dropped. Moving a block to another line or
//! re-indenting it keeps the hash; editing the spec or the block changes it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::LidRepo;
use crate::checks::{Category, CheckId, Finding, Location, Severity};
use crate::edit;
use crate::model::{CitationKind, SpecCitation, SpecFile, SpecId, SpecLine, SpecStatus};

/// The stamps file, relative to the project root.
pub const STAMPS_PATH: &str = "docs/arrows/stamps.yaml";

/// The only stamps format this version reads and writes.
pub const STAMPS_VERSION: u32 = 1;

/// The verdict `lidc stamp` records when none is given.
pub const DEFAULT_VERDICT: &str = "ok";

/// Why stamps could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum StampError {
    #[error("{STAMPS_PATH} is not valid YAML in the expected shape: {0}")]
    Parse(#[from] serde_yaml_ng::Error),
    #[error("{STAMPS_PATH} version {found} is not supported (supported: {STAMPS_VERSION})")]
    UnsupportedVersion { found: u32 },
    #[error("spec not defined: {0}")]
    UnknownSpec(String),
    #[error("spec {0} is not implemented ([x]); only implemented specs can be stamped")]
    NotImplemented(String),
    #[error("io error on {STAMPS_PATH}: {0}")]
    Io(#[from] std::io::Error),
    #[error(
        "{STAMPS_PATH} changed while stamping, perhaps by another `lidc stamp`; nothing was written, run it again"
    )]
    Changed,
}

/// The contents of the stamps file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamps {
    pub version: u32,
    #[serde(default)]
    pub stamps: BTreeMap<SpecId, Stamp>,
}

impl Default for Stamps {
    fn default() -> Self {
        Self {
            version: STAMPS_VERSION,
            stamps: BTreeMap::new(),
        }
    }
}

/// One spec's stamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub hash: String,
    #[serde(default = "default_verdict")]
    pub verdict: String,
}

fn default_verdict() -> String {
    DEFAULT_VERDICT.to_owned()
}

/// One stamp `stamp` wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StampedSpec {
    pub id: SpecId,
    pub hash: String,
    pub verdict: String,
}

/// What `stamp` wrote, and where.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stamped {
    /// The stamps file, relative to the project root.
    pub path: PathBuf,
    pub stamped: Vec<StampedSpec>,
}

impl Stamps {
    /// Read stamps from their YAML text.
    ///
    /// # Errors
    /// [`StampError::Parse`] when the text is not a stamps file, and
    /// [`StampError::UnsupportedVersion`] for another format version.
    pub fn parse(text: &str) -> Result<Self, StampError> {
        let stamps: Self = serde_yaml_ng::from_str(text)?;
        if stamps.version != STAMPS_VERSION {
            return Err(StampError::UnsupportedVersion {
                found: stamps.version,
            });
        }
        Ok(stamps)
    }

    /// The stamps as YAML.
    ///
    /// # Errors
    /// Only if serialisation fails, which plain strings cannot.
    pub fn to_yaml(&self) -> Result<String, StampError> {
        Ok(serde_yaml_ng::to_string(self)?)
    }
}

/// The project's stamps, or `None` when it has no stamps file.
///
/// # Errors
/// A [`StampError`] when the file exists but cannot be read or parsed.
pub fn read(root: &Path) -> Result<Option<Stamps>, StampError> {
    read_text(root)?
        .map(|text| Stamps::parse(&text))
        .transpose()
}

/// The stamps file's text, or `None` when there is none.
fn read_text(root: &Path) -> Result<Option<String>, StampError> {
    let path = root.join(STAMPS_PATH);
    if std::fs::symlink_metadata(&path).is_ok() {
        // inside_root strips the canonical root from the path before it
        // resolves it, so the path must start from the canonical root too.
        let real_root = std::fs::canonicalize(root)?;
        if !crate::repo::inside_root(&real_root, &real_root.join(STAMPS_PATH)) {
            // Never parse it: a parse error would quote the linked file.
            return Err(StampError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "the file resolves outside the project or to a hidden file",
            )));
        }
    }
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// [`write`] `stamps`, unless the stamps file no longer holds `read_as`,
/// the text it held (or `None`: did not exist) when the stamps were read.
/// Two runs that read the same file would otherwise both write it, and the
/// second would drop the first's stamps.
///
/// The check and the write are not one atomic step, so this narrows the
/// window for a lost update rather than closing it.
///
/// # Errors
/// [`StampError::Changed`] when the file changed; otherwise as [`write`].
fn write_if_unchanged(
    root: &Path,
    read_as: Option<&str>,
    stamps: &Stamps,
) -> Result<(), StampError> {
    if read_text(root)?.as_deref() != read_as {
        return Err(StampError::Changed);
    }
    write(root, stamps)
}

/// Write `stamps` to the project's stamps file, atomically.
///
/// # Errors
/// [`StampError::Io`] when the file cannot be written.
pub fn write(root: &Path, stamps: &Stamps) -> Result<(), StampError> {
    let path = root.join(STAMPS_PATH);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    edit::atomic_write(&path, &stamps.to_yaml()?)?;
    Ok(())
}

/// Stamp `ids`, or, without them, every implemented spec a test cites, with
/// `verdict`: record their current hashes in the stamps file, keeping the
/// entries of other specs.
///
/// # Errors
/// [`StampError::UnknownSpec`] or [`StampError::NotImplemented`] for an ID
/// that cannot be stamped, before anything is written; otherwise an error
/// reading or writing the stamps file.
pub fn stamp(repo: &LidRepo, ids: Option<&[SpecId]>, verdict: &str) -> Result<Stamped, StampError> {
    let on_disk = Buffers::new();
    let view = View::new(repo, &on_disk);
    let defined = view.definitions();
    let targets: Vec<&SpecLine> = if let Some(ids) = ids.filter(|ids| !ids.is_empty()) {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for id in ids {
            let line = defined
                .get(id)
                .ok_or_else(|| StampError::UnknownSpec(id.to_string()))?;
            if line.status != SpecStatus::Implemented {
                return Err(StampError::NotImplemented(id.to_string()));
            }
            if seen.insert(id) {
                out.push(*line);
            }
        }
        out
    } else {
        let tested: BTreeSet<&SpecId> = repo
            .citations
            .iter()
            .filter(|c| c.kind == CitationKind::Test)
            .map(|c| &c.id)
            .collect();
        defined
            .values()
            .filter(|l| l.status == SpecStatus::Implemented && tested.contains(&l.id))
            .copied()
            .collect()
    };

    let read_as = read_text(&repo.root)?;
    let mut stamps = match &read_as {
        Some(text) => Stamps::parse(text)?,
        None => Stamps::default(),
    };
    let mut files = FileCache {
        texts: HashMap::new(),
        buffers: &on_disk,
    };
    let mut stamped = Vec::new();
    for line in targets {
        let hash = spec_hash(&repo.root, &view.citations, line, &mut files);
        stamps.stamps.insert(
            line.id.clone(),
            Stamp {
                hash: hash.clone(),
                verdict: verdict.to_owned(),
            },
        );
        stamped.push(StampedSpec {
            id: line.id.clone(),
            hash,
            verdict: verdict.to_owned(),
        });
    }
    stamped.sort_by(|a, b| a.id.cmp(&b.id));
    write_if_unchanged(&repo.root, read_as.as_deref(), &stamps)?;
    Ok(Stamped {
        path: PathBuf::from(STAMPS_PATH),
        stamped,
    })
}

/// The `staleness` findings: nothing without a stamps file; otherwise a
/// warning for each stamp whose spec or citing tests changed, and for each
/// stamp whose spec is gone or no longer implemented.
#[must_use]
pub fn staleness(repo: &LidRepo) -> Vec<Finding> {
    staleness_with(repo, &Buffers::new())
}

/// Texts that stand in for files on disk, by absolute path: an editor's
/// unsaved buffers.
pub type Buffers = BTreeMap<PathBuf, String>;

/// [`staleness`] with the files in `buffers` read from there instead of
/// from disk: the stamps file, a spec file (its spec lines are read from the
/// buffer) and a test file (its citations are too).
#[must_use]
pub fn staleness_with(repo: &LidRepo, buffers: &Buffers) -> Vec<Finding> {
    let view = View::new(repo, buffers);
    let path = repo.root.join(STAMPS_PATH);
    let stamps = match buffers.get(&path) {
        Some(text) => Stamps::parse(text).map(Some),
        None => read(&repo.root),
    };
    let stamps = match stamps {
        Ok(None) => return Vec::new(),
        Ok(Some(s)) => s,
        Err(e) => {
            return vec![Finding {
                check: CheckId::Staleness,
                severity: Severity::Error,
                category: Category::Staleness,
                message: format!("cannot use the stamps file: {e}"),
                location: Some(Location { path, line: None }),
                spec: None,
                remediation: Some(format!(
                    "fix or delete {STAMPS_PATH}, then run `lidc stamp`"
                )),
                related: Vec::new(),
            }];
        }
    };
    let text = buffers
        .get(&path)
        .cloned()
        .unwrap_or_else(|| std::fs::read_to_string(&path).unwrap_or_default());
    let defined = view.definitions();
    let mut files = FileCache {
        texts: HashMap::new(),
        buffers,
    };
    let mut out = Vec::new();
    for (id, entry) in &stamps.stamps {
        let obsolete = |why: &str| Finding {
            check: CheckId::Staleness,
            severity: Severity::Warning,
            category: Category::Staleness,
            message: format!("the stamp of `{id}` is obsolete: {why}"),
            location: Some(Location {
                path: path.clone(),
                line: entry_line(&text, id),
            }),
            spec: Some(id.clone()),
            remediation: Some(format!("remove `{id}` from {STAMPS_PATH}")),
            related: Vec::new(),
        };
        let Some(line) = defined.get(id) else {
            out.push(obsolete("the spec is no longer defined"));
            continue;
        };
        if line.status != SpecStatus::Implemented {
            out.push(obsolete("the spec is no longer implemented ([x])"));
            continue;
        }
        if spec_hash(&repo.root, &view.citations, line, &mut files) != entry.hash {
            out.push(Finding {
                check: CheckId::Staleness,
                severity: Severity::Warning,
                category: Category::Staleness,
                message: format!(
                    "spec `{id}` or a test citing it changed since it was stamped (verdict: {})",
                    entry.verdict
                ),
                location: Some(Location {
                    path: view.spec_path(id),
                    line: Some(line.line),
                }),
                spec: Some(id.clone()),
                remediation: Some(format!("review it and run `lidc stamp {id}`")),
                related: Vec::new(),
            });
        }
    }
    out
}

/// The 1-based line of `id`'s entry in the stamps file text.
fn entry_line(text: &str, id: &SpecId) -> Option<usize> {
    let key = format!("{id}:");
    text.lines()
        .position(|l| l.trim_start().starts_with(&key))
        .map(|i| i + 1)
}

/// The spec files and test citations of `repo`, with those of the files in
/// `buffers` read from the buffer.
struct View {
    specs: Vec<SpecFile>,
    citations: Vec<SpecCitation>,
}

impl View {
    fn new(repo: &LidRepo, buffers: &Buffers) -> Self {
        let buffered = |p: &Path| buffers.get(&repo.root.join(p));
        let specs = repo
            .specs
            .iter()
            .map(|f| match buffered(&f.path) {
                Some(text) => crate::parse::markdown::parse_spec_file(text, &f.path),
                None => f.clone(),
            })
            .collect();
        let classifier = crate::parse::source::PathClassifier::from_arrow_docs(&repo.arrow_docs);
        let mut citations: Vec<SpecCitation> = repo
            .citations
            .iter()
            .filter(|c| c.kind == CitationKind::Test && buffered(&c.file).is_none())
            .cloned()
            .collect();
        for (abs, text) in buffers {
            let Ok(rel) = abs.strip_prefix(&repo.root) else {
                continue;
            };
            // Only a file the load scanned or would scan: one it leaves
            // out (ignored, or in a nested project) cites nothing, saved or
            // not.
            let scanned = repo
                .citations
                .iter()
                .any(|c| repo.root.join(&c.file) == *abs);
            if classifier.classify(rel) != CitationKind::Test
                || !(scanned || crate::parse::source::would_scan(&repo.root, abs))
            {
                continue;
            }
            citations.extend(
                crate::parse::source::find_citations_in_text(rel, text)
                    .into_iter()
                    .map(|c| SpecCitation {
                        id: c.id,
                        file: rel.to_path_buf(),
                        line: c.line + 1,
                        kind: CitationKind::Test,
                    }),
            );
        }
        Self { specs, citations }
    }

    /// The first definition of each spec ID.
    fn definitions(&self) -> BTreeMap<&SpecId, &SpecLine> {
        let mut out = BTreeMap::new();
        for file in &self.specs {
            for line in &file.specs {
                out.entry(&line.id).or_insert(line);
            }
        }
        out
    }

    fn spec_path(&self, id: &SpecId) -> PathBuf {
        self.specs
            .iter()
            .find(|f| f.specs.iter().any(|s| &s.id == id))
            .map(|f| f.path.clone())
            .unwrap_or_default()
    }
}

/// File texts read so far, by root-relative path, preferring `buffers`.
struct FileCache<'a> {
    texts: HashMap<PathBuf, String>,
    buffers: &'a Buffers,
}

impl FileCache<'_> {
    fn get(&mut self, root: &Path, file: &Path) -> &str {
        let buffers = self.buffers;
        self.texts.entry(file.to_path_buf()).or_insert_with(|| {
            // A cited file that cannot be read hashes as empty, which
            // changes the hash: staleness then asks for a review.
            buffers
                .get(&root.join(file))
                .cloned()
                .unwrap_or_else(|| std::fs::read_to_string(root.join(file)).unwrap_or_default())
        })
    }
}

/// The current hash of `spec` and the blocks of the tests citing it.
fn spec_hash(
    root: &Path,
    citations: &[SpecCitation],
    spec: &SpecLine,
    files: &mut FileCache,
) -> String {
    let mut sites: Vec<(&Path, usize)> = citations
        .iter()
        .filter(|c| c.kind == CitationKind::Test && c.id == spec.id)
        .map(|c| (c.file.as_path(), c.line))
        .collect();
    sites.sort_unstable();
    sites.dedup();
    let mut blocks: Vec<(String, String)> = sites
        .into_iter()
        .map(|(file, line)| {
            let rel = file.strip_prefix(root).unwrap_or(file);
            let cited: BTreeSet<usize> = citations
                .iter()
                .filter(|c| c.file == file)
                .map(|c| c.line)
                .collect();
            let text = files.get(root, rel);
            (
                rel.to_string_lossy().replace('\\', "/"),
                normalize_block(&test_block(text, line, &cited)),
            )
        })
        .collect();
    blocks.sort();
    hash(&spec.text, &blocks)
}

/// The hash of a spec's `text` and its tests' `(path, normalized block)`
/// pairs, which must already be sorted.
#[must_use]
pub fn hash(text: &str, blocks: &[(String, String)]) -> String {
    let mut h = Fnv1a::default();
    h.write(
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .as_bytes(),
    );
    for (path, block) in blocks {
        h.write(b"\0");
        h.write(path.as_bytes());
        h.write(b"\0");
        h.write(block.as_bytes());
    }
    h.hex()
}

/// 64-bit FNV-1a: stable across releases and platforms, unlike `std`'s hasher.
pub(crate) struct Fnv1a(u64);

impl Default for Fnv1a {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv1a {
    pub(crate) fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 ^= u64::from(*b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }

    pub(crate) fn hex(&self) -> String {
        format!("{:016x}", self.0)
    }
}

/// The lines of the test block of the citation on 1-based `line` of `text`,
/// by the rule in the module docs. `citations` holds the 1-based lines of
/// `text` that carry an `@spec` citation.
#[must_use]
pub(crate) fn test_block<'a>(
    text: &'a str,
    line: usize,
    citations: &BTreeSet<usize>,
) -> Vec<&'a str> {
    let lines: Vec<&str> = text.lines().collect();
    let Some(start) = line.checked_sub(1).filter(|&i| i < lines.len()) else {
        return Vec::new();
    };
    let in_body = in_body(&lines[..start], indent(lines[start]));
    let mut out = vec![lines[start]];
    let mut base = None;
    let mut deeper = false;
    let mut depth = 0i64;
    for (i, &l) in lines.iter().enumerate().skip(start + 1) {
        let trimmed = l.trim();
        if trimmed.is_empty() {
            out.push(l);
            continue;
        }
        let ind = indent(l);
        let Some(b) = base else {
            base = Some(ind);
            depth += bracket_depth(trimmed);
            out.push(l);
            continue;
        };
        if ind > b {
            deeper = true;
            out.push(l);
            continue;
        }
        if citations.contains(&(i + 1)) {
            break;
        }
        if ind < b {
            if is_closer(trimmed) {
                out.push(l);
            }
            break;
        }
        if !in_body {
            depth += bracket_depth(trimmed);
            if is_closer(trimmed) {
                if closes_scope(trimmed) && depth <= 0 {
                    out.push(l);
                    break;
                }
                // The end of a multi-line signature or attribute: what
                // follows still belongs to the test.
                deeper = false;
            } else if deeper {
                break;
            }
        }
        out.push(l);
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    out
}

/// Whether a citation indented `ind` after `before` sits inside a body
/// rather than in front of an item: its enclosing line (the nearest one
/// indented less) exists and does not open a container such as a module,
/// class or `describe`.
fn in_body(before: &[&str], ind: usize) -> bool {
    before
        .iter()
        .rev()
        .find(|l| !l.trim().is_empty() && indent(l) < ind)
        .is_some_and(|l| !opens_container(l.trim()))
}

/// Whether `trimmed` opens a container of tests, judged by its words before
/// the first `(` or quote, so names and arguments do not count.
fn opens_container(trimmed: &str) -> bool {
    const CONTAINERS: [&str; 14] = [
        "mod",
        "impl",
        "trait",
        "class",
        "object",
        "interface",
        "struct",
        "enum",
        "module",
        "namespace",
        "defmodule",
        "describe",
        "context",
        "suite",
    ];
    let head = trimmed
        .split(['(', '"', '\'', '`'])
        .next()
        .unwrap_or_default();
    head.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .any(|w| CONTAINERS.contains(&w))
}

/// Openers minus closers among `{`, `(` and `[` on a line.
fn bracket_depth(trimmed: &str) -> i64 {
    trimmed
        .chars()
        .map(|c| match c {
            '{' | '(' | '[' => 1,
            '}' | ')' | ']' => -1,
            _ => 0,
        })
        .sum()
}

/// Whether a closer line can close the test itself: a `}` or `end`, not
/// only `)` or `]`, which close a signature or attribute.
fn closes_scope(trimmed: &str) -> bool {
    !trimmed.starts_with([')', ']']) || trimmed.contains('}')
}

/// A block's lines trimmed, without blank ones, joined by newlines.
#[must_use]
pub(crate) fn normalize_block(lines: &[&str]) -> String {
    lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn indent(line: &str) -> usize {
    line.chars()
        .take_while(|c| c.is_whitespace())
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

fn is_closer(trimmed: &str) -> bool {
    trimmed.starts_with(['}', ')', ']'])
        || trimmed
            .strip_prefix("end")
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::fs;

    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_stamps_file_that_leads_out_is_refused_without_its_content() {
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret"), "API_KEY=TOP-SECRET\n").unwrap();
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("docs/arrows")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret"), root.path().join(STAMPS_PATH))
            .unwrap();
        let root = fs::canonicalize(root.path()).unwrap();
        let err = read(&root).unwrap_err().to_string();
        assert!(!err.contains("TOP-SECRET"), "{err}");
    }

    #[test]
    fn the_hash_is_64_bit_fnv_1a() {
        // FNV-1a("a"), a published test vector.
        assert_eq!(hash("a", &[]), "af63dc4c8601ec8c");
    }

    #[test]
    fn a_stamp_without_a_verdict_reads_as_ok() {
        let s = Stamps::parse("version: 1\nstamps:\n  AUTH-001:\n    hash: abc\n").unwrap();
        assert_eq!(s.stamps.values().next().unwrap().verdict, DEFAULT_VERDICT);
        assert_eq!(DEFAULT_VERDICT, "ok");
    }

    #[test]
    fn a_stamps_file_that_cannot_be_read_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(STAMPS_PATH)).unwrap();
        assert!(
            read(dir.path()).is_err(),
            "a directory is not a missing file"
        );
        assert!(read(&dir.path().join("elsewhere")).unwrap().is_none());
    }

    #[test]
    fn a_stamps_file_changed_since_it_was_read_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let stamp = |id: &str| Stamps {
            version: STAMPS_VERSION,
            stamps: [(
                SpecId::parse(id).unwrap(),
                Stamp {
                    hash: "abc".into(),
                    verdict: DEFAULT_VERDICT.into(),
                },
            )]
            .into(),
        };
        // Another run creates the file after this one found none.
        write(root, &stamp("A-1")).unwrap();
        let theirs = fs::read_to_string(root.join(STAMPS_PATH)).unwrap();
        assert!(matches!(
            write_if_unchanged(root, None, &stamp("B-1")),
            Err(StampError::Changed)
        ));
        // And changes it after this one read it.
        write(root, &stamp("C-1")).unwrap();
        assert!(matches!(
            write_if_unchanged(root, Some(&theirs), &stamp("B-1")),
            Err(StampError::Changed)
        ));
        let kept = read(root).unwrap().unwrap();
        assert_eq!(kept, stamp("C-1"), "the other run's stamps survive");
        // Unchanged since read: written.
        let now = fs::read_to_string(root.join(STAMPS_PATH)).unwrap();
        write_if_unchanged(root, Some(&now), &stamp("B-1")).unwrap();
        assert_eq!(read(root).unwrap().unwrap(), stamp("B-1"));
    }

    #[test]
    fn block_edges_follow_indentation_tabs_and_closers() {
        // A dedent to a line that is no closer ends the block before it.
        let text = "fn a() {\n    // @spec A-1\n    check();\nlet x = 1;\n";
        assert_eq!(block(text, 2), ["    // @spec A-1", "    check();"]);
        // A tab counts as four columns, so it is level with four spaces.
        let text = "// @spec A-1\n    #[test]\n\tfn a() {\n        x();\n    }\n";
        assert_eq!(
            block(text, 1),
            [
                "// @spec A-1",
                "    #[test]",
                "\tfn a() {",
                "        x();",
                "    }"
            ]
        );
        // `end_of_x` is a word, not Ruby's `end`.
        let text = "# @spec A-1\nit 'works' do\n  check\nend_of_suite\n";
        assert_eq!(block(text, 1), ["# @spec A-1", "it 'works' do", "  check"]);
    }

    #[test]
    fn a_rust_block_runs_to_its_closing_brace() {
        let text = "use x;\n\n// @spec A-1\n#[test]\n#[ignore]\nfn a() {\n    let v = 1;\n\n    assert!(v == 1);\n}\n\nfn b() {}\n";
        assert_eq!(
            block(text, 3),
            [
                "// @spec A-1",
                "#[test]",
                "#[ignore]",
                "fn a() {",
                "    let v = 1;",
                "",
                "    assert!(v == 1);",
                "}"
            ]
        );
    }

    #[test]
    fn a_python_block_ends_at_the_next_line_back_at_its_indentation() {
        let text = "# @spec A-1\n@pytest.mark.slow\ndef test_a():\n    x = 1\n    assert x\n\ndef test_b():\n    pass\n";
        assert_eq!(
            block(text, 1),
            [
                "# @spec A-1",
                "@pytest.mark.slow",
                "def test_a():",
                "    x = 1",
                "    assert x"
            ]
        );
    }

    #[test]
    fn a_block_ends_at_the_next_citation() {
        let text = "// @spec A-1\n#[test]\n// @spec A-2\nfn a() {\n}\n";
        assert_eq!(block(text, 1), ["// @spec A-1", "#[test]"]);
        assert_eq!(block(text, 3), ["// @spec A-2", "fn a() {", "}"]);
    }

    #[test]
    fn a_citation_inside_a_body_runs_to_the_closing_brace() {
        let text = "fn a() {\n    // @spec A-1\n    check();\n}\nfn b() {}\n";
        assert_eq!(block(text, 2), ["    // @spec A-1", "    check();", "}"]);
    }

    #[test]
    fn a_ruby_block_includes_its_end() {
        let text = "# @spec A-1\nit 'works' do\n  expect(1).to eq 1\nend\nendpoint\n";
        assert_eq!(
            block(text, 1),
            ["# @spec A-1", "it 'works' do", "  expect(1).to eq 1", "end"]
        );
        assert!(!is_closer("endpoint()"));
    }

    #[test]
    fn the_end_of_file_ends_a_block() {
        assert_eq!(block("x\n// @spec A-1\n", 2), ["// @spec A-1"]);
        assert_eq!(block("x\n", 5), Vec::<&str>::new());
    }

    /// The block of the citation on `line`, knowing the text's citations.
    fn block(text: &str, line: usize) -> Vec<&str> {
        let cited = crate::parse::source::find_citations_in_text(Path::new("t.rs"), text)
            .into_iter()
            .map(|c| c.line + 1)
            .collect();
        test_block(text, line, &cited)
    }

    #[test]
    fn a_nested_block_at_the_base_does_not_end_a_body_citation() {
        let text = "fn a() {\n    // @spec A-1\n    let x = 1;\n    if x {\n        foo();\n    }\n    assert!(x);\n}\nfn b() {}\n";
        assert_eq!(
            block(text, 2),
            [
                "    // @spec A-1",
                "    let x = 1;",
                "    if x {",
                "        foo();",
                "    }",
                "    assert!(x);",
                "}"
            ]
        );
    }

    #[test]
    fn a_multi_line_rust_signature_keeps_the_body() {
        let text =
            "// @spec A-1\n#[test]\nfn a(\n    x: u8,\n) {\n    assert!(x);\n}\n\nfn b() {}\n";
        assert_eq!(
            block(text, 1),
            [
                "// @spec A-1",
                "#[test]",
                "fn a(",
                "    x: u8,",
                ") {",
                "    assert!(x);",
                "}"
            ]
        );
    }

    #[test]
    fn a_multi_line_python_signature_keeps_the_body() {
        let text = "# @spec A-1\ndef test_a(\n    fixture,\n):\n    assert fixture\n\ndef test_b():\n    pass\n";
        assert_eq!(
            block(text, 1),
            [
                "# @spec A-1",
                "def test_a(",
                "    fixture,",
                "):",
                "    assert fixture"
            ]
        );
    }

    #[test]
    fn a_multi_line_attribute_keeps_the_function() {
        let text = "// @spec A-1\n#[test_case(\n    1,\n)]\nfn a(x: u8) {\n    assert!(x);\n}\nfn b() {}\n";
        assert_eq!(
            block(text, 1),
            [
                "// @spec A-1",
                "#[test_case(",
                "    1,",
                ")]",
                "fn a(x: u8) {",
                "    assert!(x);",
                "}"
            ]
        );
    }

    #[test]
    fn a_test_in_a_container_still_ends_at_its_closer() {
        let text = "class TestA:\n    # @spec A-1\n    def test_a(self):\n        assert 1\n\n    def test_b(self):\n        pass\n";
        assert_eq!(
            block(text, 2),
            [
                "    # @spec A-1",
                "    def test_a(self):",
                "        assert 1"
            ]
        );
    }

    #[test]
    fn an_spec_substring_in_a_string_does_not_end_the_block() {
        let text = "fn a() {\n    // @spec A-1\n    let a = 1;\n    let src = \"// @spec X-1\";\n    assert!(check(src));\n}\n";
        assert_eq!(
            block(text, 2),
            [
                "    // @spec A-1",
                "    let a = 1;",
                "    let src = \"// @spec X-1\";",
                "    assert!(check(src));",
                "}"
            ]
        );
    }

    #[test]
    fn hash_format_is_stable() {
        // Every committed stamps.yaml entry holds this format's output: a
        // change here marks all of them stale.
        assert_eq!(
            hash(
                "the system shall work.",
                &[("tests/a.rs".into(), "// @spec A-1\nfn a() {\n}".into())]
            ),
            "5125f043ecd69802"
        );
    }

    fn block_hash(text: &str, file: &str, line: usize) -> String {
        hash(
            "the system shall work.",
            &[(file.to_owned(), normalize_block(&block(text, line)))],
        )
    }

    #[test]
    fn moving_or_reindenting_a_block_keeps_the_hash() {
        let a = "// @spec A-1\n#[test]\nfn a() {\n    assert!(true);\n}\n";
        let moved = "use y;\n\n\n// @spec A-1\n#[test]\nfn a() {\n\n        assert!(true);\n}\n";
        let indented = "mod t {\n    // @spec A-1\n    #[test]\n    fn a() {\n        assert!(true);\n    }\n}\n";
        let h = block_hash(a, "tests/a.rs", 1);
        assert_eq!(h.len(), 16);
        assert_eq!(block_hash(moved, "tests/a.rs", 4), h);
        assert_eq!(block_hash(indented, "tests/a.rs", 2), h);
        assert_eq!(
            hash(
                "the  system\nshall   work.",
                &[("tests/a.rs".into(), normalize_block(&block(a, 1)))]
            ),
            h,
            "whitespace in the spec text is collapsed"
        );
    }

    #[test]
    fn editing_the_spec_or_the_block_changes_the_hash() {
        let a = "// @spec A-1\n#[test]\nfn a() {\n    assert!(true);\n}\n";
        let edited = "// @spec A-1\n#[test]\nfn a() {\n    assert!(false);\n}\n";
        let h = block_hash(a, "tests/a.rs", 1);
        assert_ne!(block_hash(edited, "tests/a.rs", 1), h);
        assert_ne!(block_hash(a, "tests/b.rs", 1), h);
        let blocks = [("tests/a.rs".to_owned(), normalize_block(&block(a, 1)))];
        assert_ne!(hash("the system shall not work.", &blocks), h);
    }

    fn project(dir: &Path) -> LidRepo {
        let w = |rel: &str, text: &str| {
            let p = dir.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        };
        w(
            "docs/arrows/index.yaml",
            "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
        );
        w("docs/arrows/auth.md", "# auth\n");
        w(
            "docs/intent/auth/auth-specs.md",
            "# auth\n\n- [x] **AUTH-001**: a.\n- [x] **AUTH-002**: b.\n- [ ] **AUTH-003**: c.\n- [x] **AUTH-004**: d.\n",
        );
        w(
            "tests/a.rs",
            "// @spec AUTH-001\n#[test]\nfn a() {\n    assert!(true);\n}\n\n// @spec AUTH-002\n#[test]\nfn b() {\n    assert!(true);\n}\n",
        );
        LidRepo::discover(dir).unwrap()
    }

    fn ids(stamped: &Stamped) -> Vec<&str> {
        stamped.stamped.iter().map(|s| s.id.as_str()).collect()
    }

    #[test]
    fn unsaved_buffers_stand_in_for_the_files_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let repo = project(dir.path());
        stamp(&repo, None, "ok").unwrap();
        let stale = |buffers: &Buffers| -> Vec<String> {
            staleness_with(&repo, buffers)
                .iter()
                .map(|f| f.spec.as_ref().unwrap().to_string())
                .collect()
        };
        let test = repo.root.join("tests/a.rs");
        let specs = repo.root.join("docs/intent/auth/auth-specs.md");
        let on_disk = fs::read_to_string(&test).unwrap();
        assert_eq!(stale(&Buffers::new()).len(), 0);

        // The finding is on the spec line, in the spec file.
        let edited_once = on_disk.replacen("assert!(true)", "assert!(false)", 1);
        let got = staleness_with(&repo, &Buffers::from([(test.clone(), edited_once)]));
        assert_eq!(
            got[0].location.as_ref().unwrap().path,
            repo.specs[0].path,
            "{got:?}"
        );

        // Editing AUTH-002's test block, unsaved.
        let edited = on_disk.replacen(
            "fn b() {\n    assert!(true);",
            "fn b() {\n    assert!(false);",
            1,
        );
        let mut buffers = Buffers::from([(test.clone(), edited)]);
        assert_eq!(stale(&buffers), ["AUTH-002"]);
        // Moving the tests down: the citations are read from the buffer too.
        buffers.insert(test.clone(), format!("use x;\n\n{on_disk}"));
        assert_eq!(stale(&buffers).len(), 0);
        // Undoing the edit clears it, as does the text on disk.
        buffers.insert(test.clone(), on_disk);
        assert_eq!(stale(&buffers).len(), 0);

        // Editing AUTH-001's text in the unsaved spec file.
        let spec_text = fs::read_to_string(&specs)
            .unwrap()
            .replace("**AUTH-001**: a.", "**AUTH-001**: a, changed.");
        buffers.insert(specs, spec_text);
        assert_eq!(stale(&buffers), ["AUTH-001"]);
        assert!(stale(&Buffers::new()).is_empty(), "disk is unchanged");
    }

    #[test]
    fn a_stale_spec_is_reported_in_its_own_spec_file() {
        let dir = tempfile::tempdir().unwrap();
        let repo = project(dir.path());
        let billing = dir.path().join("docs/intent/billing/billing-specs.md");
        fs::create_dir_all(billing.parent().unwrap()).unwrap();
        fs::write(&billing, "# billing\n\n- [x] **BILL-001**: e.\n").unwrap();
        fs::write(
            dir.path().join("tests/b.rs"),
            "// @spec BILL-001\n#[test]\nfn bill() {}\n",
        )
        .unwrap();
        let repo = LidRepo::discover(&repo.root).unwrap();
        stamp(&repo, None, "ok").unwrap();
        let billing = repo.root.join("docs/intent/billing/billing-specs.md");
        let edited = Buffers::from([(
            billing.clone(),
            "# billing\n\n- [x] **BILL-001**: e, changed.\n".into(),
        )]);
        let got = staleness_with(&repo, &edited);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            repo.root.join(&got[0].location.as_ref().unwrap().path),
            billing
        );
    }

    #[test]
    fn a_buffered_stamps_file_or_test_file_is_read_from_the_buffer() {
        let dir = tempfile::tempdir().unwrap();
        let repo = project(dir.path());
        stamp(&repo, None, "ok").unwrap();
        let stamps = repo.root.join(STAMPS_PATH);
        let on_disk = fs::read_to_string(&stamps).unwrap();

        // An entry edited in the buffered stamps file.
        let rehashed = on_disk.replacen("hash: ", "hash: 0", 1);
        let got = staleness_with(&repo, &Buffers::from([(stamps.clone(), rehashed)]));
        assert_eq!(got.len(), 1, "{got:?}");
        // A buffered stamps file that does not parse is the error, at the file.
        let got = staleness_with(
            &repo,
            &Buffers::from([(stamps.clone(), "version: [".into())]),
        );
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].severity, Severity::Error);
        assert_eq!(got[0].location.as_ref().unwrap().path, stamps);

        // A new test file that exists only in a buffer cites AUTH-001 too,
        // which changes AUTH-001's hash.
        let new_test = repo.root.join("tests/b.rs");
        let got = staleness_with(
            &repo,
            &Buffers::from([(new_test, "// @spec AUTH-001\n#[test]\nfn c() {}\n".into())]),
        );
        let ids: Vec<String> = got
            .iter()
            .map(|f| f.spec.as_ref().unwrap().to_string())
            .collect();
        assert_eq!(ids, ["AUTH-001"]);
        // A buffer that is not a test file, outside the project, or a saved
        // file the load left out (here: one in a nested project) adds nothing.
        let nested = repo.root.join("tests/fixture");
        fs::create_dir_all(nested.join("docs/arrows")).unwrap();
        fs::write(
            nested.join("docs/arrows/index.yaml"),
            "schema_version: 2\narrows: {}\n",
        )
        .unwrap();
        let fixture = nested.join("tests/x.rs");
        fs::create_dir_all(fixture.parent().unwrap()).unwrap();
        fs::write(&fixture, "// @spec AUTH-001\n").unwrap();
        let elsewhere = Buffers::from([
            (fixture, "// @spec AUTH-001\n".into()),
            (
                repo.root.join("src/lib.rs"),
                "// @spec AUTH-001\nfn d() {}\n".into(),
            ),
            (
                PathBuf::from("/elsewhere/tests/x.rs"),
                "// @spec AUTH-001\n".into(),
            ),
        ]);
        assert_eq!(staleness_with(&repo, &elsewhere).len(), 0);
    }

    #[test]
    fn a_first_citation_in_a_saved_uncited_test_file_is_read() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("tests")).unwrap();
        fs::write(dir.path().join("tests/b.rs"), "#[test]\nfn c() {}\n").unwrap();
        let repo = project(dir.path());
        stamp(&repo, None, "ok").unwrap();
        let b = repo.root.join("tests/b.rs");
        let got = staleness_with(
            &repo,
            &Buffers::from([(b, "// @spec AUTH-001\n#[test]\nfn c() {}\n".into())]),
        );
        let ids: Vec<String> = got
            .iter()
            .map(|f| f.spec.as_ref().unwrap().to_string())
            .collect();
        assert_eq!(ids, ["AUTH-001"], "{got:?}");
    }

    #[test]
    fn a_new_buffer_the_load_would_leave_out_cites_nothing() {
        let dir = tempfile::tempdir().unwrap();
        // `.gitignore` applies only inside a git repository.
        fs::create_dir_all(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join(".gitignore"), "tests/gen/\n").unwrap();
        let repo = project(dir.path());
        stamp(&repo, None, "ok").unwrap();
        let nested = repo.root.join("tests/fixture");
        fs::create_dir_all(nested.join("docs/arrows")).unwrap();
        fs::write(
            nested.join("docs/arrows/index.yaml"),
            "schema_version: 2\narrows: {}\n",
        )
        .unwrap();
        for unsaved in [
            nested.join("tests/new.rs"),
            repo.root.join("tests/gen/new.rs"),
            repo.root.join("tests/.hidden/new.rs"),
        ] {
            let got = staleness_with(
                &repo,
                &Buffers::from([(unsaved.clone(), "// @spec AUTH-001\n".into())]),
            );
            assert_eq!(got.len(), 0, "{unsaved:?}: {got:?}");
        }
    }

    #[test]
    fn stamping_without_ids_records_every_tested_implemented_spec() {
        let dir = tempfile::tempdir().unwrap();
        let repo = project(dir.path());
        let got = stamp(&repo, None, DEFAULT_VERDICT).unwrap();
        assert_eq!(ids(&got), ["AUTH-001", "AUTH-002"]);
        assert_eq!(got.path, Path::new(STAMPS_PATH));
        let stamps = read(dir.path()).unwrap().unwrap();
        assert_eq!(stamps.stamps.len(), 2);
        assert_eq!(stamps.stamps.values().next().unwrap().verdict, "ok");
    }

    #[test]
    fn stamping_some_ids_keeps_the_other_entries() {
        let dir = tempfile::tempdir().unwrap();
        let repo = project(dir.path());
        stamp(&repo, None, "ok").unwrap();
        let one = [SpecId::parse("AUTH-004").unwrap()];
        let got = stamp(&repo, Some(&one), "reviewed by mz").unwrap();
        assert_eq!(ids(&got), ["AUTH-004"]);
        let stamps = read(dir.path()).unwrap().unwrap();
        let keys: Vec<&str> = stamps.stamps.keys().map(SpecId::as_str).collect();
        assert_eq!(keys, ["AUTH-001", "AUTH-002", "AUTH-004"]);
        assert_eq!(stamps.stamps[&one[0]].verdict, "reviewed by mz");
    }

    #[test]
    fn an_unknown_or_open_spec_cannot_be_stamped() {
        let dir = tempfile::tempdir().unwrap();
        let repo = project(dir.path());
        let open = [SpecId::parse("AUTH-003").unwrap()];
        assert!(matches!(
            stamp(&repo, Some(&open), "ok"),
            Err(StampError::NotImplemented(_))
        ));
        let unknown = [SpecId::parse("AUTH-999").unwrap()];
        assert!(matches!(
            stamp(&repo, Some(&unknown), "ok"),
            Err(StampError::UnknownSpec(_))
        ));
        assert!(read(dir.path()).unwrap().is_none(), "nothing was written");
    }

    #[test]
    fn an_unknown_version_is_an_error() {
        assert!(matches!(
            Stamps::parse("version: 2\nstamps: {}\n"),
            Err(StampError::UnsupportedVersion { found: 2 })
        ));
        assert!(Stamps::parse("version: 1\n").unwrap().stamps.is_empty());
    }

    fn messages(repo: &LidRepo) -> Vec<(Severity, String)> {
        staleness(repo)
            .into_iter()
            .map(|f| (f.severity, f.message))
            .collect()
    }

    #[test]
    fn staleness_reports_nothing_without_a_stamps_file() {
        let dir = tempfile::tempdir().unwrap();
        let repo = project(dir.path());
        assert_eq!(messages(&repo), []);
    }

    #[test]
    fn staleness_reports_nothing_while_nothing_changed() {
        let dir = tempfile::tempdir().unwrap();
        let repo = project(dir.path());
        stamp(&repo, None, "ok").unwrap();
        // Re-indenting and moving the tests keeps their hash.
        let test = dir.path().join("tests/a.rs");
        let moved = format!(
            "\n\n{}",
            fs::read_to_string(&test).unwrap().replace("    ", "\t")
        );
        fs::write(&test, moved).unwrap();
        let repo = LidRepo::discover(dir.path()).unwrap();
        assert_eq!(messages(&repo), []);
    }

    #[test]
    fn staleness_warns_when_a_citing_test_or_the_spec_changed() {
        let dir = tempfile::tempdir().unwrap();
        let repo = project(dir.path());
        stamp(&repo, None, "ok").unwrap();
        let test_file = dir.path().join("tests/a.rs");
        let text = fs::read_to_string(&test_file).unwrap();
        fs::write(
            &test_file,
            text.replacen("assert!(true)", "assert!(1 > 0)", 1),
        )
        .unwrap();
        let specs_file = dir.path().join("docs/intent/auth/auth-specs.md");
        let text = fs::read_to_string(&specs_file).unwrap();
        fs::write(
            &specs_file,
            text.replace("**AUTH-002**: b.", "**AUTH-002**: b, now."),
        )
        .unwrap();

        let repo = LidRepo::discover(dir.path()).unwrap();
        let findings = staleness(&repo);
        let got: Vec<(&str, Severity)> = findings
            .iter()
            .map(|f| (f.spec.as_ref().unwrap().as_str(), f.severity))
            .collect();
        assert_eq!(
            got,
            [
                ("AUTH-001", Severity::Warning),
                ("AUTH-002", Severity::Warning)
            ]
        );
        assert_eq!(
            findings[0].message,
            "spec `AUTH-001` or a test citing it changed since it was stamped (verdict: ok)"
        );
        assert_eq!(findings[0].location.as_ref().unwrap().line, Some(3));
        assert_eq!(findings[0].category, Category::Staleness);
        assert_eq!(
            findings[0].remediation.as_deref(),
            Some("review it and run `lidc stamp AUTH-001`")
        );

        stamp(&repo, None, "ok").unwrap();
        assert_eq!(messages(&LidRepo::discover(dir.path()).unwrap()), []);
    }

    #[test]
    fn staleness_warns_when_a_line_after_a_nested_block_changed() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        let test_file = dir.path().join("tests/d.rs");
        let body = "#[test]\nfn d() {\n    // @spec AUTH-004\n    let x = 1;\n    if x == 1 {\n        foo();\n    }\n    assert!(x == 1);\n}\n";
        fs::write(&test_file, body).unwrap();
        stamp(&LidRepo::discover(dir.path()).unwrap(), None, "ok").unwrap();
        fs::write(&test_file, body.replace("x == 1);", "x == 2);")).unwrap();

        let findings = staleness(&LidRepo::discover(dir.path()).unwrap());
        let got: Vec<(&str, Severity)> = findings
            .iter()
            .map(|f| (f.spec.as_ref().unwrap().as_str(), f.severity))
            .collect();
        assert_eq!(got, [("AUTH-004", Severity::Warning)]);
    }

    #[test]
    fn staleness_warns_about_obsolete_stamps() {
        let dir = tempfile::tempdir().unwrap();
        let repo = project(dir.path());
        stamp(&repo, None, "ok").unwrap();
        let specs = dir.path().join("docs/intent/auth/auth-specs.md");
        let text = fs::read_to_string(&specs).unwrap();
        let text = text
            .replace("- [x] **AUTH-001**: a.\n", "")
            .replace("- [x] **AUTH-002**", "- [ ] **AUTH-002**");
        fs::write(&specs, text).unwrap();

        let repo = LidRepo::discover(dir.path()).unwrap();
        let findings = staleness(&repo);
        assert_eq!(
            messages(&repo),
            [
                (
                    Severity::Warning,
                    "the stamp of `AUTH-001` is obsolete: the spec is no longer defined".into()
                ),
                (
                    Severity::Warning,
                    "the stamp of `AUTH-002` is obsolete: the spec is no longer implemented ([x])"
                        .into()
                ),
            ]
        );
        let loc = findings[0].location.as_ref().unwrap();
        assert!(loc.path.ends_with(STAMPS_PATH));
        assert_eq!(loc.line, Some(3));
    }

    #[test]
    fn an_unreadable_stamps_file_is_one_error() {
        let dir = tempfile::tempdir().unwrap();
        let repo = project(dir.path());
        fs::write(dir.path().join(STAMPS_PATH), "version: 1\nstamps: [oops\n").unwrap();
        let findings = staleness(&repo);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, Severity::Error);
        assert_eq!(findings[0].check, CheckId::Staleness);
        assert!(
            findings[0]
                .location
                .as_ref()
                .unwrap()
                .path
                .ends_with(STAMPS_PATH)
        );
        // A stamps file that cannot be read is not overwritten.
        assert!(stamp(&repo, None, "ok").is_err());
    }
}
