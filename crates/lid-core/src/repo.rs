//! Project discovery and aggregate state for a LID-shaped repository.
//!
//! Given a starting path, walks upward to find the nearest
//! `docs/arrows/index.yaml`, then loads every artifact the coherence
//! checks consult: the index, every spec file under `docs/intent/`
//! (matched by `*-specs.md`), every design doc under `docs/intent/`
//! (matched by `*-design.md`), the root high-level design
//! (`docs/high-level-design.md`, when present), every arrow detail doc
//! under `docs/arrows/`, and every `@spec` citation in source files
//! reachable from the root.
//!
//! Supports `schema_version` 1 (flat `docs/specs/` and `docs/llds/`, see
//! [`Layout::Flat`]) and 2 (the `docs/intent/` tree). Any other version makes
//! `discover` return `LidError::UnsupportedSchemaVersion`, so callers never
//! receive a partially-loaded repo from an unknown layout.
//!
//! All stored paths are absolute (after canonicalising the discovered
//! root). Presenting them as repo-relative is a concern of the CLI / LSP
//! adapters, not of the model.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::error::{LidError, Result};
use crate::model::{
    ArrowDoc, ArrowIndex, DecisionDoc, DecisionScope, LldDoc, SpecCitation, SpecFile,
};
use crate::parse;

/// Schema versions this build of lid-tooling can parse correctly.
///
/// 1 is LID's flat layout (`docs/specs/`, `docs/llds/`), 2 the `docs/intent/`
/// tree of LID v1.2.0 and later. See [`Layout`].
/// When a new LID schema ships, add its version here alongside the new loader.
const SUPPORTED_SCHEMA_VERSIONS: &[u32] = &[1, 2];

/// Where a project keeps its intent documents, set by its `schema_version`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Schema 2: one folder per node under `docs/intent/`, with
    /// `<node>-specs.md` and `<node>-design.md`.
    Tree,
    /// Schema 1: flat `docs/specs/*.md` spec files and `docs/llds/*.md`
    /// design docs, plus any file an arrow doc lists under EARS or LLD.
    Flat,
}

/// An artifact discovery refused to load because it leads outside the
/// project or to a hidden path. The `schema` check reports each one as a
/// warning. Neither variant holds the resolved target: what was refused is
/// named only by what the project itself contains.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Skipped {
    /// A visible-named symlink inside the project, found by a walk or as the
    /// root HLD, whose target is outside the project or hidden. `path` is
    /// the link's own absolute path under the root.
    Link { path: PathBuf },
    /// An `### HLD`, `### LLD` or `### EARS` reference in the arrow doc at
    /// `arrow_doc` that leaves the project, names a hidden path, or passes
    /// through an in-project link that leads out (unless a walk already
    /// reported that link). `raw` is the bullet as written.
    Reference { arrow_doc: PathBuf, raw: String },
}

impl Layout {
    /// The layout of `schema_version`, if it is supported.
    #[must_use]
    pub fn for_schema(version: u32) -> Option<Self> {
        match version {
            1 => Some(Self::Flat),
            2 => Some(Self::Tree),
            _ => None,
        }
    }
}

/// Aggregate state for one LID-shaped project.
#[derive(Debug, Clone)]
pub struct LidRepo {
    /// Absolute, canonicalised path to the project root — the parent of
    /// `docs/arrows/index.yaml`.
    pub root: PathBuf,
    pub index: ArrowIndex,
    pub specs: Vec<SpecFile>,
    pub llds: Vec<LldDoc>,
    pub arrow_docs: Vec<ArrowDoc>,
    /// Sorted by `(file, line)`.
    pub citations: Vec<SpecCitation>,
    /// Standalone decision documents: project-level (`docs/decisions/`) and
    /// per-node (`docs/intent/<node>/decisions/`), sorted by path.
    pub decision_docs: Vec<DecisionDoc>,
    /// The root high-level design (`docs/high-level-design.md`), parsed like
    /// a design doc. `None` when the file does not exist. Kept apart from
    /// `llds` so the per-node design-doc checks do not apply to it.
    pub root_hld: Option<LldDoc>,
    /// Links and references discovery refused to load, sorted and without
    /// duplicates. See [`Skipped`].
    pub skipped: Vec<Skipped>,
}

impl LidRepo {
    /// The repo root at or above `start`: the nearest directory holding
    /// `docs/arrows/index.yaml`. Lets a caller place an error from
    /// [`LidRepo::discover`] when loading the repo itself failed.
    ///
    /// # Errors
    ///
    /// [`LidError::NotALidRepo`] when there is none, [`LidError::Io`]
    /// when `start` cannot be resolved.
    pub fn find_root(start: &Path) -> Result<PathBuf> {
        find_root(start)
    }

    /// Discover and load a LID repository.
    ///
    /// Walks upward from `start` looking for `docs/arrows/index.yaml`, then
    /// loads every artifact the coherence checks need. Stops at the first
    /// match; does not search siblings.
    ///
    /// # Errors
    /// - [`LidError::NotALidRepo`] when no `docs/arrows/index.yaml` is
    ///   reachable above `start`.
    /// - [`LidError::Io`] when a discovered file cannot be read.
    /// - [`LidError::Yaml`] when a discovered YAML file is malformed.
    ///
    /// The content of Markdown files never fails discovery: a spec line
    /// with an invalid ID is recorded in [`SpecFile::malformed`] and
    /// reported by the `spec-id-format` check.
    ///
    /// [`SpecFile::malformed`]: crate::model::SpecFile::malformed
    pub fn discover(start: &Path) -> Result<Self> {
        let root = find_root(start)?;
        let index_path = root.join("docs").join("arrows").join("index.yaml");
        if !inside_root(&root, &index_path) {
            return Err(LidError::IndexOutsideProject { path: index_path });
        }
        let index = parse::yaml::load_from_path(&index_path)?;

        if !SUPPORTED_SCHEMA_VERSIONS.contains(&index.schema_version) {
            return Err(LidError::UnsupportedSchemaVersion {
                found: index.schema_version,
                supported: SUPPORTED_SCHEMA_VERSIONS,
            });
        }

        let mut skipped = Vec::new();
        let arrow_docs = load_md_tree(
            &root,
            &root.join("docs").join("arrows"),
            ".md",
            parse::markdown::load_arrow_doc,
            &mut skipped,
        )?;
        let (specs, llds) = match Layout::for_schema(index.schema_version) {
            Some(Layout::Flat) => {
                let docs = root.join("docs");
                let ears = arrow_docs.iter().flat_map(|a| &a.references.ears);
                let lld = arrow_docs.iter().flat_map(|a| &a.references.lld);
                let spec_paths = flat_paths(&root, &docs.join("specs"), ears, &mut skipped)?;
                let lld_paths = flat_paths(&root, &docs.join("llds"), lld, &mut skipped)?;
                (
                    load_paths(&spec_paths, parse::markdown::load_spec_file)?,
                    load_paths(&lld_paths, parse::markdown::load_lld)?,
                )
            }
            _ => (
                load_md_tree(
                    &root,
                    &root.join("docs").join("intent"),
                    "-specs.md",
                    parse::markdown::load_spec_file,
                    &mut skipped,
                )?,
                load_md_tree(
                    &root,
                    &root.join("docs").join("intent"),
                    "-design.md",
                    parse::markdown::load_lld,
                    &mut skipped,
                )?,
            ),
        };

        let citations = parse::source::scan_path_with(
            &root,
            &parse::source::PathClassifier::from_arrow_docs(&arrow_docs),
        );
        let decision_docs = collect_decision_docs(&root, &mut skipped)?;
        let hld_path = root.join("docs").join("high-level-design.md");
        let root_hld = if !inside_root(&root, &hld_path) {
            note_link(&hld_path, &mut skipped);
            None
        } else if hld_path.is_file() {
            Some(parse::markdown::load_lld(&hld_path)?)
        } else {
            None
        };
        // After every walk, so a reference through a link a walk already
        // reported is not reported twice.
        for doc in &arrow_docs {
            let refs = &doc.references;
            for raw in refs.hld.iter().chain(&refs.lld).chain(&refs.ears) {
                let report = match refusal(&root, raw) {
                    None => false,
                    Some(Refusal::Link(link)) => !skipped.contains(&Skipped::Link { path: link }),
                    Some(Refusal::Outside | Refusal::Hidden) => true,
                };
                if report {
                    skipped.push(Skipped::Reference {
                        arrow_doc: doc.path.clone(),
                        raw: raw.clone(),
                    });
                }
            }
        }
        skipped.sort();
        skipped.dedup();

        Ok(Self {
            root,
            index,
            specs,
            llds,
            arrow_docs,
            citations,
            decision_docs,
            root_hld,
            skipped,
        })
    }
}

impl LidRepo {
    /// The project's [`Layout`], from its `schema_version`.
    #[must_use]
    pub fn layout(&self) -> Layout {
        Layout::for_schema(self.index.schema_version).unwrap_or(Layout::Tree)
    }
}

/// Walk upward from `start` looking for the nearest directory that
/// contains `docs/arrows/index.yaml`. Returns the absolute path to that
/// directory (the LID project root).
fn find_root(start: &Path) -> Result<PathBuf> {
    let absolute = fs::canonicalize(start).map_err(|source| LidError::Io {
        path: start.to_path_buf(),
        source,
    })?;
    let mut current = absolute.as_path();
    loop {
        if current
            .join("docs")
            .join("arrows")
            .join("index.yaml")
            .is_file()
        {
            return Ok(current.to_path_buf());
        }
        let Some(parent) = current.parent() else {
            return Err(LidError::NotALidRepo { start: absolute });
        };
        current = parent;
    }
}

/// A schema-1 project's files of one kind: every Markdown file under `dir`,
/// and every existing Markdown file inside the project that an arrow doc
/// lists in `refs`, sorted and without duplicates. A listed path with a
/// [`refusal`] is not loaded; [`LidRepo::discover`] records it.
fn flat_paths<'a>(
    root: &Path,
    dir: &Path,
    refs: impl Iterator<Item = &'a String>,
    skipped: &mut Vec<Skipped>,
) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    if walkable(root, dir, skipped) {
        collect_md_paths(root, dir, ".md", &mut paths, skipped)?;
    }
    for raw in refs {
        if refusal(root, raw).is_some() {
            continue;
        }
        let Some(p) = parse::markdown::arrow_ref_path(raw)
            .and_then(|rel| lexically_under_root(root, Path::new(rel)))
        else {
            continue;
        };
        if p.is_file()
            && inside_root(root, &p)
            && p.extension().and_then(|e| e.to_str()) == Some("md")
            && !is_non_artifact_filename(&p)
        {
            paths.push(p);
        }
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

fn load_paths<T, F>(paths: &[PathBuf], load: F) -> Result<Vec<T>>
where
    F: Fn(&Path) -> Result<T>,
{
    paths.iter().map(|p| load(p)).collect()
}

/// Recursively walk `dir`, loading every `*.md` file whose name ends with
/// `suffix` (pass `".md"` to match all markdown files). Skips README.md and
/// `_`-prefixed files. Results are sorted by path for deterministic ordering.
fn load_md_tree<T, F>(
    root: &Path,
    dir: &Path,
    suffix: &str,
    load: F,
    skipped: &mut Vec<Skipped>,
) -> Result<Vec<T>>
where
    F: Fn(&Path) -> Result<T>,
{
    if !walkable(root, dir, skipped) {
        return Ok(Vec::new());
    }
    let mut paths: Vec<PathBuf> = Vec::new();
    collect_md_paths(root, dir, suffix, &mut paths, skipped)?;
    paths.sort();
    let mut out = Vec::with_capacity(paths.len());
    for p in paths {
        out.push(load(&p)?);
    }
    Ok(out)
}

/// Whether `path` resolves inside `root` (which is canonical) and neither
/// it nor its resolved target is hidden. Lexical containment is not enough:
/// a `..` reference or a symlink can lead out of the project, or to an
/// in-project `.env`. The resolved path alone is not enough either: a
/// hidden-named link (`.old -> auth`) resolves to a visible directory.
pub(crate) fn inside_root(root: &Path, path: &Path) -> bool {
    let visible_under_root = |p: &Path| {
        p.strip_prefix(root).is_ok_and(|rel| {
            !rel.components().any(|c| {
                matches!(c, std::path::Component::Normal(n) if n.to_string_lossy().starts_with('.'))
            })
        })
    };
    visible_under_root(path) && fs::canonicalize(path).is_ok_and(|real| visible_under_root(&real))
}

/// Record `path`, which discovery refused, in `skipped` when it is a symlink
/// whose own name could be an artifact: a visible `.md` file that is not
/// `README.md` or `_`-prefixed, or a name with no extension, which could be
/// a folder. Only the name and the link itself are read, never its target,
/// so the record is the same whether or not the target exists. A
/// hidden-named entry is skipped silently, as any hidden file is.
fn note_link(path: &Path, skipped: &mut Vec<Skipped>) {
    let visible = path
        .file_name()
        .is_some_and(|n| !n.to_string_lossy().starts_with('.'));
    let could_load = path.extension().is_none()
        || (path.extension().is_some_and(|e| e == "md") && !is_non_artifact_filename(path));
    if visible && could_load && fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
    {
        skipped.push(Skipped::Link {
            path: path.to_path_buf(),
        });
    }
}

/// Whether a walk may start at `dir`: it is a directory inside the project.
/// A walk root that is a link leading out is recorded in `skipped`.
fn walkable(root: &Path, dir: &Path, skipped: &mut Vec<Skipped>) -> bool {
    if inside_root(root, dir) {
        dir.is_dir()
    } else {
        note_link(dir, skipped);
        false
    }
}

/// `rel` joined to `root` with `.` and `..` resolved by name alone, when the
/// result stays under `root`; `None` when it climbs out. An absolute `rel`
/// stands on its own. `rel`'s own components are resolved, so a `..` is
/// never folded into a verbatim (`\\?\`) root. No filesystem access, so
/// the answer says nothing about what exists outside the project.
fn lexically_under_root(root: &Path, rel: &Path) -> Option<PathBuf> {
    let mut out = if rel.has_root() {
        PathBuf::new()
    } else {
        root.to_path_buf()
    };
    for c in rel.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if out == root || !out.pop() {
                    return None;
                }
            }
            other => out.push(other),
        }
    }
    out.starts_with(root).then_some(out)
}

/// Why discovery refuses the path an `### HLD`, `### LLD` or `### EARS`
/// bullet names.
#[derive(Debug)]
pub(crate) enum Refusal {
    /// It leaves the project by name: a `..` above the root, or an absolute
    /// path outside it.
    Outside,
    /// A component below the root is hidden.
    Hidden,
    /// It passes through this in-project symlink, which leads outside the
    /// project, to a hidden path, or nowhere.
    Link(PathBuf),
}

/// The [`Refusal`] for an arrow-doc bullet, or `None` when the path it names
/// may be loaded (or names no path). The answer never depends on what exists
/// outside the project: names are judged first, then each in-project
/// component is read with `symlink_metadata`, which does not follow links,
/// and a link is judged the same whether or not its target exists.
pub(crate) fn refusal(root: &Path, raw: &str) -> Option<Refusal> {
    let rel = parse::markdown::arrow_ref_path(raw)?;
    let Some(lexical) = lexically_under_root(root, Path::new(rel)) else {
        return Some(Refusal::Outside);
    };
    let below = lexical.strip_prefix(root).ok()?;
    if below
        .components()
        .any(|c| matches!(c, Component::Normal(n) if n.to_string_lossy().starts_with('.')))
    {
        return Some(Refusal::Hidden);
    }
    let mut at = root.to_path_buf();
    for c in below.components() {
        at.push(c);
        match fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() && !inside_root(root, &at) => {
                return Some(Refusal::Link(at));
            }
            Ok(_) => {}
            // Nothing there (or unreadable) inside the project: the rest of
            // the path cannot lead anywhere, and reference-coherence reports
            // a missing file.
            Err(_) => return None,
        }
    }
    None
}

fn collect_md_paths(
    root: &Path,
    dir: &Path,
    suffix: &str,
    out: &mut Vec<PathBuf>,
    skipped: &mut Vec<Skipped>,
) -> Result<()> {
    for entry in fs::read_dir(dir).map_err(|source| LidError::Io {
        path: dir.to_path_buf(),
        source,
    })? {
        let entry = entry.map_err(|source| LidError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        if !inside_root(root, &path) {
            note_link(&path, skipped);
            continue;
        }
        if path.is_dir() {
            collect_md_paths(root, &path, suffix, out, skipped)?;
        } else if path.is_file()
            && path.extension().and_then(|e| e.to_str()) == Some("md")
            && !is_non_artifact_filename(&path)
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(suffix))
        {
            out.push(path);
        }
    }
    Ok(())
}

/// Collect all standalone decision documents for the project.
///
/// Two scan locations:
/// * `<root>/docs/decisions/` — project-level decision docs
/// * `<root>/docs/intent/**/decisions/` — per-node decision docs; the
///   segment name is the folder immediately above the `decisions/` directory
fn collect_decision_docs(root: &Path, skipped: &mut Vec<Skipped>) -> Result<Vec<DecisionDoc>> {
    let mut docs: Vec<DecisionDoc> = Vec::new();

    // Project-level: docs/decisions/*.md
    let project_dir = root.join("docs").join("decisions");
    if walkable(root, &project_dir, skipped) {
        collect_flat_decision_docs(
            root,
            &project_dir,
            &DecisionScope::Project,
            &mut docs,
            skipped,
        )?;
    }

    // Per-node: walk docs/intent/ looking for `decisions/` subdirectories
    let intent_dir = root.join("docs").join("intent");
    if walkable(root, &intent_dir, skipped) {
        collect_node_decision_docs(root, &intent_dir, &mut docs, skipped)?;
    }

    docs.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(docs)
}

/// Load all `.md` files in `dir` with the given scope (flat, non-recursive).
fn collect_flat_decision_docs(
    root: &Path,
    dir: &Path,
    scope: &DecisionScope,
    out: &mut Vec<DecisionDoc>,
    skipped: &mut Vec<Skipped>,
) -> Result<()> {
    for entry in fs::read_dir(dir).map_err(|source| LidError::Io {
        path: dir.to_path_buf(),
        source,
    })? {
        let entry = entry.map_err(|source| LidError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        if !inside_root(root, &path) {
            note_link(&path, skipped);
        } else if path.is_file()
            && path.extension().and_then(|e| e.to_str()) == Some("md")
            && !is_non_artifact_filename(&path)
        {
            out.push(parse::markdown::load_decision_doc(&path, scope.clone())?);
        }
    }
    Ok(())
}

/// Recursively walk `dir` (under `docs/intent/`). When a subdirectory named
/// `"decisions"` is found, load its `.md` files with `DecisionScope::Node`
/// keyed to the parent folder name. All other subdirectories are recursed into.
fn collect_node_decision_docs(
    root: &Path,
    dir: &Path,
    out: &mut Vec<DecisionDoc>,
    skipped: &mut Vec<Skipped>,
) -> Result<()> {
    for entry in fs::read_dir(dir).map_err(|source| LidError::Io {
        path: dir.to_path_buf(),
        source,
    })? {
        let entry = entry.map_err(|source| LidError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        if !inside_root(root, &path) {
            note_link(&path, skipped);
            continue;
        }
        if !path.is_dir() {
            continue;
        }
        if path.file_name().and_then(|n| n.to_str()) == Some("decisions") {
            // The segment is the name of the directory that *contains* decisions/
            let segment = path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("unknown")
                .to_owned();
            collect_flat_decision_docs(
                root,
                &path,
                &DecisionScope::Node { segment },
                out,
                skipped,
            )?;
        } else {
            collect_node_decision_docs(root, &path, out, skipped)?;
        }
    }
    Ok(())
}

fn is_non_artifact_filename(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    name.eq_ignore_ascii_case("README.md") || name.starts_with('_')
}

impl LidRepo {
    /// The prefix a spec file's IDs use: its non-blank frontmatter `prefix:`, else
    /// the one its path under `docs/intent/` implies. The two sources the
    /// `spec-id-format` and `path-coherent-prefix` checks treat as
    /// authoritative.
    #[must_use]
    pub fn effective_prefix(&self, file: &SpecFile) -> Option<String> {
        file.prefix
            .clone()
            .filter(|p| !p.trim().is_empty())
            .or_else(|| self.design_prefix(file))
            .or_else(|| crate::checks::derive_prefix(&self.root, &file.path))
    }

    /// The `prefix:` declared by a design doc in the same folder as `file`
    /// (LID 1.4 puts it there), when exactly one prefix is declared.
    #[must_use]
    pub fn design_prefix(&self, file: &SpecFile) -> Option<String> {
        self.design_prefix_in(file.path.parent()?)
    }

    /// The `prefix:` declared by the design docs in `dir`, when exactly one
    /// prefix is declared. Takes a folder so an editor can ask for a spec file
    /// that is new or unsaved.
    #[must_use]
    pub fn design_prefix_in(&self, dir: &Path) -> Option<String> {
        let mut prefixes: Vec<&str> = self
            .llds
            .iter()
            .filter(|d| d.path.parent() == Some(dir))
            .filter_map(|d| d.prefix.as_deref())
            .filter(|p| !p.trim().is_empty())
            .collect();
        prefixes.dedup();
        match prefixes.as_slice() {
            [one] => Some((*one).to_owned()),
            _ => None,
        }
    }

    /// The next spec ID for `file`: one past the highest number of its
    /// effective prefix in use anywhere in the project, and never below the
    /// file's `next:` frontmatter, which records the highest number ever
    /// issued so a deleted ID is not offered again.
    #[must_use]
    pub fn next_spec_id(&self, file: &SpecFile) -> Option<crate::model::SpecId> {
        let prefix = self.effective_prefix(file)?;
        let ids: Vec<&crate::model::SpecId> = self
            .specs
            .iter()
            .flat_map(|f| f.specs.iter().map(|s| &s.id))
            .collect();
        let from_ids = crate::spec_ids::next_spec_id(&prefix, ids.iter().copied())?;
        let text = std::fs::read_to_string(self.root.join(&file.path)).unwrap_or_default();
        crate::spec_ids::at_least_recorded_next(from_ids, &text)
    }

    /// The spec file of segment `segment`: the one named
    /// `<segment>-specs.md`, as the Intent Navigator does. Matching by file
    /// name rather than ID prefix keeps `auth` from counting `authz` specs.
    /// In a schema-1 project a file the segment's arrow doc lists under
    /// `### EARS`, or `docs/specs/<segment>.md`, comes first.
    #[must_use]
    pub fn segment_spec_file(&self, segment: &str) -> Option<&SpecFile> {
        let name = format!("{segment}-specs.md");
        let flat = self.flat_segment_paths(segment, "specs");
        self.specs
            .iter()
            .find(|f| flat.contains(&self.root.join(&f.path)))
            .or_else(|| {
                self.specs
                    .iter()
                    .find(|f| f.path.file_name().and_then(|n| n.to_str()) == Some(name.as_str()))
            })
    }

    /// The design docs of segment `segment`: every LLD named
    /// `<segment>-design.md`, wherever it sits under `docs/intent/`. Matching
    /// by file name, as `segment_spec_file` does, keeps `auth` from matching
    /// `authz-design.md`. In a schema-1 project, the LLDs the segment's arrow
    /// doc lists under `### LLD`, or `docs/llds/<segment>.md`, when there are
    /// any. Empty when there is none.
    #[must_use]
    pub fn segment_design_docs(&self, segment: &str) -> Vec<&LldDoc> {
        let flat = self.flat_segment_paths(segment, "llds");
        let listed: Vec<&LldDoc> = self
            .llds
            .iter()
            .filter(|d| flat.contains(&self.root.join(&d.path)))
            .collect();
        if !listed.is_empty() {
            return listed;
        }
        let name = format!("{segment}-design.md");
        self.llds
            .iter()
            .filter(|d| d.path.file_name().and_then(|n| n.to_str()) == Some(name.as_str()))
            .collect()
    }

    /// In a schema-1 project, where segment `segment`'s files of one kind
    /// (`"specs"` or `"llds"`) may be: what its arrow doc lists under
    /// `### EARS` or `### LLD`, then `docs/<kind>/<segment>.md`. Absolute.
    /// Empty in a schema-2 project.
    fn flat_segment_paths(&self, segment: &str, kind: &str) -> Vec<PathBuf> {
        if self.layout() != Layout::Flat {
            return Vec::new();
        }
        let arrows = self.root.join("docs").join("arrows");
        let doc = self
            .index
            .arrows
            .iter()
            .find(|(id, _)| id.as_ref() == segment)
            .and_then(|(_, seg)| {
                let doc_path = arrows.join(&seg.detail);
                self.arrow_docs
                    .iter()
                    .find(|d| self.root.join(&d.path) == doc_path)
            });
        let refs = doc.map_or(&[][..], |d| {
            if kind == "llds" {
                &d.references.lld[..]
            } else {
                &d.references.ears[..]
            }
        });
        let mut paths: Vec<PathBuf> = refs
            .iter()
            .filter_map(|raw| parse::markdown::arrow_ref_path(raw))
            .map(|rel| self.root.join(rel))
            .collect();
        paths.push(
            self.root
                .join("docs")
                .join(kind)
                .join(format!("{segment}.md")),
        );
        paths
    }

    /// The spec files whose effective prefix `P` owns `id`, i.e. `id`
    /// starts with `P-`. Only the longest matching prefix counts, so
    /// `AUTH-UI-001` belongs to an `AUTH-UI` file before an `AUTH` one.
    /// Several files when they tie on that prefix; empty when none matches.
    #[must_use]
    pub fn spec_files_owning(&self, id: &crate::SpecId) -> Vec<&SpecFile> {
        let owned: Vec<(usize, &SpecFile)> = self
            .specs
            .iter()
            .filter_map(|f| {
                let p = self.effective_prefix(f)?;
                let rest = id.as_str().strip_prefix(p.as_str())?;
                rest.starts_with('-').then_some((p.len(), f))
            })
            .collect();
        let Some(longest) = owned.iter().map(|(len, _)| *len).max() else {
            return Vec::new();
        };
        owned
            .into_iter()
            .filter(|(len, _)| *len == longest)
            .map(|(_, f)| f)
            .collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::model::CitationKind;

    #[test]
    fn discover_classifies_citations_by_the_arrow_docs_test_lists() {
        let dir = build_repo();
        let root = dir.path();
        fs::write(
            root.join("docs/arrows/auth.md"),
            "# Arrow: auth\n\n## References\n\n### Tests / Build checks\n- `checks/` — smoke\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("checks")).unwrap();
        fs::write(root.join("checks/smoke.sh"), "# @spec AUTH-001\n").unwrap();

        let repo = LidRepo::discover(root).unwrap();
        let kinds: Vec<CitationKind> = repo
            .citations
            .iter()
            .filter(|c| c.file.ends_with("checks/smoke.sh"))
            .map(|c| c.kind)
            .collect();
        assert_eq!(kinds, vec![CitationKind::Test]);
    }

    /// Build a minimal schema v2 LID-shaped tempdir for tests.
    ///
    /// Layout:
    /// ```text
    /// {root}/
    ///   docs/
    ///     arrows/
    ///       index.yaml        (schema_version: 2)
    ///       auth.md
    ///       README.md         (skipped)
    ///     intent/
    ///       auth/
    ///         auth-specs.md
    ///         auth-design.md
    ///         _template.md    (skipped)
    ///   src/
    ///     auth.rs (with @spec citations)
    /// ```
    fn build_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("docs/arrows")).unwrap();
        fs::create_dir_all(root.join("docs/intent/auth")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();

        fs::write(
            root.join("docs/arrows/index.yaml"),
            "\
schema_version: 2
arrows:
  auth:
    status: MAPPED
    detail: auth.md
    blocks: []
    blockedBy: []
",
        )
        .unwrap();

        fs::write(
            root.join("docs/arrows/auth.md"),
            "\
# Arrow: auth

## References

### LLD
- docs/intent/auth/auth-design.md

### EARS
- docs/intent/auth/auth-specs.md
",
        )
        .unwrap();

        // README.md should be ignored; _template.md should be ignored.
        fs::write(root.join("docs/arrows/README.md"), "directory README").unwrap();
        fs::write(root.join("docs/intent/auth/_template.md"), "template").unwrap();

        fs::write(
            root.join("docs/intent/auth/auth-specs.md"),
            "\
# auth specs

- [x] **AUTH-001**: When the user logs in, the system SHALL ...
- [ ] **AUTH-002**: Another requirement.
",
        )
        .unwrap();

        fs::write(
            root.join("docs/intent/auth/auth-design.md"),
            "\
# Design: auth

## Decisions & Alternatives

| Decision | Chosen | Alternatives | Rationale |
| --- | --- | --- | --- |
| Session store | Redis | Memcached | Latency |
",
        )
        .unwrap();

        fs::write(
            root.join("src/auth.rs"),
            "// @spec AUTH-001\nfn login() {}\n",
        )
        .unwrap();

        dir
    }

    fn build_repo_with_decisions() -> tempfile::TempDir {
        let dir = build_repo();
        let root = dir.path();
        // Project-level decision
        fs::create_dir_all(root.join("docs/decisions")).unwrap();
        fs::write(
            root.join("docs/decisions/arch.md"),
            "# Architecture: Use PostgreSQL\n\nWe chose PostgreSQL because…\n",
        )
        .unwrap();
        // Per-node decision inside auth
        fs::create_dir_all(root.join("docs/intent/auth/decisions")).unwrap();
        fs::write(
            root.join("docs/intent/auth/decisions/token-format.md"),
            "# Token Format: JWT\n\nWe chose JWT because…\n",
        )
        .unwrap();
        // Per-node decision without H1 (to test empty title path)
        fs::write(
            root.join("docs/intent/auth/decisions/no-title.md"),
            "Some prose with no heading.\n",
        )
        .unwrap();
        dir
    }

    #[test]
    fn discover_finds_root_at_starting_path() {
        let repo_dir = build_repo();
        let repo = LidRepo::discover(repo_dir.path()).unwrap();
        let canonical_root = fs::canonicalize(repo_dir.path()).unwrap();
        assert_eq!(repo.root, canonical_root);
    }

    #[test]
    fn discover_walks_upward_from_subdirectory() {
        let repo_dir = build_repo();
        let start = repo_dir.path().join("src");
        let repo = LidRepo::discover(&start).unwrap();
        let canonical_root = fs::canonicalize(repo_dir.path()).unwrap();
        assert_eq!(repo.root, canonical_root);
    }

    #[test]
    fn discover_loads_root_hld_apart_from_design_docs() {
        let repo_dir = build_repo();
        let root = repo_dir.path();
        assert!(LidRepo::discover(root).unwrap().root_hld.is_none());

        fs::write(
            root.join("docs/high-level-design.md"),
            "# HLD\n\n- [x] **APP-001**: The system shall exist.\n",
        )
        .unwrap();
        let repo = LidRepo::discover(root).unwrap();
        let hld = repo.root_hld.as_ref().unwrap();
        assert!(hld.path.ends_with("docs/high-level-design.md"));
        assert_eq!(hld.spec_lines.len(), 1);
        assert_eq!(hld.spec_lines[0].line, 3);
        assert_eq!(repo.llds.len(), 1, "HLD must not join the design docs");
    }

    #[test]
    fn discover_fails_when_no_lid_layout_present() {
        let dir = tempfile::tempdir().unwrap();
        let err = LidRepo::discover(dir.path()).unwrap_err();
        assert!(matches!(err, LidError::NotALidRepo { .. }), "got {err:?}");
    }

    #[test]
    fn discover_loads_all_artifact_categories() {
        let repo_dir = build_repo();
        let repo = LidRepo::discover(repo_dir.path()).unwrap();

        assert_eq!(repo.index.arrows.len(), 1);
        assert_eq!(repo.specs.len(), 1, "specs: {:?}", repo.specs);
        assert_eq!(repo.specs[0].specs.len(), 2);
        assert_eq!(repo.llds.len(), 1);
        assert_eq!(repo.llds[0].decisions.len(), 1);
        assert_eq!(
            repo.arrow_docs.len(),
            1,
            "arrow_docs: {:?}",
            repo.arrow_docs
        );
        assert!(
            repo.decision_docs.is_empty(),
            "expected no decision docs in base repo"
        );
    }

    #[test]
    fn discover_loads_project_level_decision_docs() {
        let repo_dir = build_repo_with_decisions();
        let repo = LidRepo::discover(repo_dir.path()).unwrap();

        let project_docs: Vec<_> = repo
            .decision_docs
            .iter()
            .filter(|d| matches!(d.scope, crate::model::DecisionScope::Project))
            .collect();
        assert_eq!(project_docs.len(), 1, "expected 1 project decision doc");
        assert_eq!(project_docs[0].title, "Architecture: Use PostgreSQL");
    }

    #[test]
    fn discover_loads_per_node_decision_docs() {
        let repo_dir = build_repo_with_decisions();
        let repo = LidRepo::discover(repo_dir.path()).unwrap();

        let node_docs: Vec<_> = repo
            .decision_docs
            .iter()
            .filter(|d| matches!(&d.scope, crate::model::DecisionScope::Node { segment } if segment == "auth"))
            .collect();
        assert_eq!(node_docs.len(), 2, "expected 2 auth decision docs");
        let titled = node_docs.iter().find(|d| d.title == "Token Format: JWT");
        assert!(titled.is_some(), "expected titled decision doc");
    }

    #[test]
    fn discover_records_empty_title_when_no_h1() {
        let repo_dir = build_repo_with_decisions();
        let repo = LidRepo::discover(repo_dir.path()).unwrap();

        let no_title = repo
            .decision_docs
            .iter()
            .find(|d| d.path.ends_with("no-title.md"))
            .unwrap();
        assert!(no_title.title.is_empty(), "{:?}", no_title.title);
    }

    fn loaded_paths(repo: &LidRepo) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = repo.specs.iter().map(|s| s.path.clone()).collect();
        paths.extend(repo.llds.iter().map(|l| l.path.clone()));
        paths.extend(repo.decision_docs.iter().map(|d| d.path.clone()));
        paths.extend(repo.root_hld.iter().map(|h| h.path.clone()));
        paths
    }

    fn assert_nothing_from_outside(repo: &LidRepo) {
        for p in loaded_paths(repo) {
            let real = fs::canonicalize(&p).unwrap();
            assert!(
                real.starts_with(&repo.root),
                "loaded from outside: {}",
                p.display()
            );
        }
        let texts: Vec<&str> = repo
            .specs
            .iter()
            .flat_map(|f| &f.specs)
            .map(|s| s.text.as_str())
            .collect();
        assert!(texts.iter().all(|t| !t.contains("TOP-SECRET")), "{texts:?}");
    }

    #[test]
    fn a_schema_1_reference_with_dotdot_loads_nothing_outside_the_project() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("proj");
        fs::create_dir_all(root.join("docs/arrows")).unwrap();
        fs::create_dir_all(root.join("docs/specs")).unwrap();
        fs::create_dir_all(parent.path().join("other")).unwrap();
        fs::write(
            parent.path().join("other/secret.md"),
            "- [x] **SEC-001**: TOP-SECRET line\n",
        )
        .unwrap();
        fs::write(
            root.join("docs/arrows/index.yaml"),
            "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
        )
        .unwrap();
        fs::write(
            root.join("docs/arrows/auth.md"),
            "# auth\n\n## References\n\n### EARS\n- docs/specs/auth-specs.md\n- ../other/secret.md\n",
        )
        .unwrap();
        fs::write(
            root.join("docs/specs/auth-specs.md"),
            "- [x] **AUTH-001**: The system shall log in.\n",
        )
        .unwrap();
        let repo = LidRepo::discover(&root).unwrap();
        assert_eq!(repo.specs.len(), 1);
        assert_nothing_from_outside(&repo);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_out_of_the_project_are_not_loaded() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        fs::write(
            outside.path().join("secret.md"),
            "# Outside\n\n- [x] **SEC-001**: TOP-SECRET via symlink\n",
        )
        .unwrap();
        let secret = outside.path().join("secret.md");
        let repo_dir = build_repo_with_decisions();
        let root = repo_dir.path();
        symlink(&secret, root.join("docs/intent/auth/linked-specs.md")).unwrap();
        symlink(&secret, root.join("docs/intent/auth/linked-design.md")).unwrap();
        symlink(&secret, root.join("docs/decisions/linked.md")).unwrap();
        symlink(outside.path(), root.join("docs/intent/elsewhere")).unwrap();
        symlink(&secret, root.join("docs/high-level-design.md")).unwrap();
        let repo = LidRepo::discover(root).unwrap();
        assert!(repo.root_hld.is_none());
        assert_nothing_from_outside(&repo);
        let link = |rel: &str| Skipped::Link {
            path: repo.root.join(rel),
        };
        assert_eq!(
            repo.skipped,
            vec![
                link("docs/decisions/linked.md"),
                link("docs/high-level-design.md"),
                link("docs/intent/auth/linked-design.md"),
                link("docs/intent/auth/linked-specs.md"),
                link("docs/intent/elsewhere"),
            ]
        );

        let flat = tempfile::tempdir().unwrap();
        let froot = flat.path();
        fs::create_dir_all(froot.join("docs/arrows")).unwrap();
        fs::create_dir_all(froot.join("docs/specs")).unwrap();
        fs::write(
            froot.join("docs/arrows/index.yaml"),
            "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
        )
        .unwrap();
        fs::write(
            froot.join("docs/arrows/auth.md"),
            "# auth\n\n## References\n\n### EARS\n- docs/specs/listed.md\n",
        )
        .unwrap();
        symlink(&secret, froot.join("docs/specs/walked.md")).unwrap();
        symlink(&secret, froot.join("docs/specs/listed.md")).unwrap();
        let repo = LidRepo::discover(froot).unwrap();
        assert_nothing_from_outside(&repo);
        assert_eq!(
            repo.skipped,
            vec![
                Skipped::Link {
                    path: repo.root.join("docs/specs/listed.md"),
                },
                Skipped::Link {
                    path: repo.root.join("docs/specs/walked.md"),
                },
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_index_yaml_that_leads_out_is_refused_without_its_content() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret"), "API_KEY=TOP-SECRET\n").unwrap();
        let valid = outside.path().join("lid");
        fs::create_dir_all(valid.join("docs/arrows")).unwrap();
        fs::write(
            valid.join("docs/arrows/index.yaml"),
            "schema_version: 2\narrows:\n  leak:\n    status: MAPPED\n    detail: leak.md\n    drift: TOP-SECRET\n",
        )
        .unwrap();

        let to_file = tempfile::tempdir().unwrap();
        fs::create_dir_all(to_file.path().join("docs/arrows")).unwrap();
        symlink(
            outside.path().join("secret"),
            to_file.path().join("docs/arrows/index.yaml"),
        )
        .unwrap();

        let to_env = tempfile::tempdir().unwrap();
        fs::create_dir_all(to_env.path().join("docs/arrows")).unwrap();
        fs::write(to_env.path().join(".env"), "API_KEY=TOP-SECRET\n").unwrap();
        symlink("../../.env", to_env.path().join("docs/arrows/index.yaml")).unwrap();

        let to_dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(to_dir.path().join("docs")).unwrap();
        symlink(valid.join("docs/arrows"), to_dir.path().join("docs/arrows")).unwrap();

        for dir in [&to_file, &to_env, &to_dir] {
            let err = LidRepo::discover(dir.path()).unwrap_err().to_string();
            assert!(!err.contains("TOP-SECRET"), "{err}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_to_an_in_project_hidden_file_is_not_loaded() {
        use std::os::unix::fs::symlink;
        let repo_dir = build_repo();
        let root = repo_dir.path();
        fs::write(root.join(".env"), "- [x] **SEC-001**: TOP-SECRET in .env\n").unwrap();
        symlink("../../../.env", root.join("docs/intent/auth/env-specs.md")).unwrap();
        let repo = LidRepo::discover(root).unwrap();
        assert_nothing_from_outside(&repo);
    }

    #[cfg(unix)]
    #[test]
    fn a_hidden_named_symlink_to_a_visible_dir_is_not_walked() {
        use std::os::unix::fs::symlink;
        let repo_dir = build_repo();
        let root = repo_dir.path();
        symlink("auth", root.join("docs/intent/.old")).unwrap();
        let repo = LidRepo::discover(root).unwrap();
        let loaded: Vec<PathBuf> = loaded_paths(&repo);
        assert!(
            loaded
                .iter()
                .all(|p| !p.to_string_lossy().contains("/.old/")),
            "{loaded:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn refusal_judges_leaving_and_hidden_by_name_alone() {
        let root = Path::new("/proj");
        for inside in [
            "docs/specs/a.md",
            "./docs/a.md",
            "docs/../docs/a.md",
            "`docs/x/../a.md` (note)",
            "/proj/docs/a.md",
            "not a path at all",
        ] {
            assert!(refusal(root, inside).is_none(), "{inside}");
        }
        for outside in [
            "../shared/x-specs.md",
            "docs/../../x.md",
            "`../x.md` — shared",
            "/elsewhere/x.md",
            "/proj/../x.md",
            "/projector/x.md",
        ] {
            assert!(
                matches!(refusal(root, outside), Some(Refusal::Outside)),
                "{outside}"
            );
        }
        for hidden in ["docs/.drafts/a.md", "./.env", "docs/x/../.git/config"] {
            assert!(
                matches!(refusal(root, hidden), Some(Refusal::Hidden)),
                "{hidden}"
            );
        }
    }

    #[test]
    fn discover_skips_readme_and_underscore_files() {
        let repo_dir = build_repo();
        let repo = LidRepo::discover(repo_dir.path()).unwrap();
        // README.md sits in docs/arrows/ but must not be loaded as an arrow doc.
        assert!(
            repo.arrow_docs
                .iter()
                .all(|d| !d.path.ends_with("README.md")),
            "README.md should have been skipped: {:?}",
            repo.arrow_docs
        );
        assert!(
            repo.specs.iter().all(|s| !s.path.ends_with("_template.md")),
            "_template.md should have been skipped"
        );
    }

    #[test]
    fn discover_collects_source_citations() {
        let repo_dir = build_repo();
        let repo = LidRepo::discover(repo_dir.path()).unwrap();
        assert!(
            repo.citations.iter().any(|c| c.id.as_str() == "AUTH-001"),
            "expected AUTH-001 citation, got {:?}",
            repo.citations
        );
    }

    #[test]
    fn discover_propagates_yaml_errors() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("docs/arrows")).unwrap();
        fs::write(
            root.join("docs/arrows/index.yaml"),
            "schema_version: nope\n",
        )
        .unwrap();
        let err = LidRepo::discover(root).unwrap_err();
        assert!(matches!(err, LidError::Yaml { .. }), "got {err:?}");
    }

    #[test]
    fn a_schema_1_arrow_doc_adds_only_existing_markdown_artifacts_inside() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = dir.path();
        let w = |rel: &str, text: &str| {
            let p = root.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        };
        let elsewhere = outside.path().join("far.md");
        fs::write(&elsewhere, "- [ ] **FAR-001**: x.\n").unwrap();
        w(
            "docs/arrows/index.yaml",
            "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
        );
        w(
            "docs/arrows/auth.md",
            &format!(
                "# auth\n\n## References\n\n### EARS\n- docs/other/ok.md\n- docs/other/notes.txt\n- docs/other/README.md\n- docs/other/missing.md\n- {}\n",
                elsewhere.display()
            ),
        );
        w("docs/other/ok.md", "- [ ] **AUTH-001**: x.\n");
        w("docs/other/notes.txt", "- [ ] **AUTH-002**: x.\n");
        w("docs/other/README.md", "- [ ] **AUTH-003**: x.\n");
        let repo = LidRepo::discover(root).unwrap();
        let files: Vec<String> = repo
            .specs
            .iter()
            .map(|f| {
                f.path
                    .strip_prefix(&repo.root)
                    .unwrap_or(&f.path)
                    .display()
                    .to_string()
            })
            .collect();
        assert_eq!(files, ["docs/other/ok.md"]);
    }

    #[test]
    fn discover_rejects_unsupported_schema_version() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("docs/arrows")).unwrap();
        fs::write(
            root.join("docs/arrows/index.yaml"),
            "schema_version: 3\narrows: {}\n",
        )
        .unwrap();
        let err = LidRepo::discover(root).unwrap_err();
        assert!(
            matches!(err, LidError::UnsupportedSchemaVersion { found: 3, .. }),
            "got {err:?}"
        );
    }

    #[test]
    fn a_schema_1_project_loads_its_flat_specs_and_llds() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let w = |rel: &str, text: &str| {
            let p = root.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        };
        w(
            "docs/arrows/index.yaml",
            "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
        );
        w(
            "docs/arrows/auth.md",
            "# auth\n\n## References\n\n### LLD\n- docs/llds/auth.md (the design)\n\n### EARS\n- docs/specs/auth-specs.md (2 specs)\n- docs/other/extra.md\n",
        );
        w("docs/llds/auth.md", "# Auth design\n");
        w(
            "docs/specs/auth-specs.md",
            "# auth\n\n- [x] **AUTH-001**: The system shall log in.\n",
        );
        // A spec file without the suffix, as some schema-1 projects name them.
        w(
            "docs/specs/billing.md",
            "# billing\n\n- [ ] **BILL-001**: The system shall bill.\n",
        );
        w(
            "docs/other/extra.md",
            "# extra\n\n- [ ] **AUTH-002**: The system shall log out.\n",
        );
        w("docs/specs/README.md", "notes\n");

        let repo = LidRepo::discover(root).unwrap();

        assert_eq!(repo.layout(), Layout::Flat);
        assert_eq!(Layout::for_schema(2), Some(Layout::Tree));
        assert_eq!(Layout::for_schema(3), None);
        let ids: Vec<String> = repo
            .specs
            .iter()
            .flat_map(|f| f.specs.iter().map(|s| s.id.to_string()))
            .collect();
        assert_eq!(ids, ["AUTH-002", "AUTH-001", "BILL-001"]);
        assert_eq!(repo.llds.len(), 1);
    }

    #[test]
    fn discover_records_malformed_spec_lines_instead_of_failing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("docs/arrows")).unwrap();
        fs::create_dir_all(root.join("docs/intent/bad")).unwrap();
        fs::write(
            root.join("docs/arrows/index.yaml"),
            "schema_version: 2\narrows: {}\n",
        )
        .unwrap();
        // Spec line with a no-digit ID: recorded on the file, not fatal.
        fs::write(
            root.join("docs/intent/bad/bad-specs.md"),
            "- [x] **BAD-Z**: missing digit\n",
        )
        .unwrap();
        let repo = LidRepo::discover(root).unwrap();
        assert_eq!(repo.specs.len(), 1);
        assert_eq!(repo.specs[0].specs, vec![]);
        assert_eq!(repo.specs[0].malformed.len(), 1);
        assert_eq!(repo.specs[0].malformed[0].line, 1);
    }

    mod owning {
        use std::collections::BTreeMap;

        use crate::model::SpecFile;
        use crate::model::{ArrowIndex, Unmapped};
        use crate::{LidRepo, SpecId};
        use std::path::{Path, PathBuf};

        fn file(rel: &str, prefix: Option<&str>) -> SpecFile {
            SpecFile {
                path: PathBuf::from("/r").join(rel),
                specs: vec![],
                implementing_artifacts: vec![],
                lld: None,
                prefix: prefix.map(str::to_owned),
                malformed: vec![],
            }
        }

        fn repo(specs: Vec<SpecFile>) -> LidRepo {
            LidRepo {
                root: PathBuf::from("/r"),
                index: ArrowIndex {
                    problems: Vec::new(),
                    settings: crate::model::Settings::default(),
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
                root_hld: None,
                skipped: Vec::new(),
            }
        }

        fn owners<'a>(r: &'a LidRepo, id: &str) -> Vec<&'a Path> {
            r.spec_files_owning(&SpecId::parse(id).unwrap())
                .into_iter()
                .map(|f| f.path.as_path())
                .collect()
        }

        #[test]
        fn declared_prefix_wins_over_the_path() {
            let r = repo(vec![file("docs/intent/auth/auth-specs.md", Some("LOGIN"))]);
            assert_eq!(
                owners(&r, "LOGIN-001"),
                vec![Path::new("/r/docs/intent/auth/auth-specs.md")]
            );
            assert_eq!(owners(&r, "AUTH-001"), Vec::<&Path>::new());
        }

        #[test]
        fn path_prefix_applies_without_frontmatter() {
            let r = repo(vec![file("docs/intent/auth/ui/ui-specs.md", None)]);
            assert_eq!(owners(&r, "AUTH-UI-001").len(), 1);
            assert_eq!(r.effective_prefix(&r.specs[0]).as_deref(), Some("AUTH-UI"));
        }

        #[test]
        fn effective_prefix_takes_the_design_doc_between_specs_and_path() {
            let design = |rel: &str, prefix: &str| crate::model::LldDoc {
                path: PathBuf::from("/r").join(rel),
                prefix: Some(prefix.into()),
                decisions_table: false,
                decisions: vec![],
                spec_lines: vec![],
            };
            let prefix = |r: &LidRepo| r.effective_prefix(&r.specs[0]);
            let mut r = repo(vec![file("docs/intent/seg/x-specs.md", None)]);
            r.llds = vec![design("docs/intent/seg/x-design.md", "A")];
            assert_eq!(prefix(&r).as_deref(), Some("A"));

            r.specs[0].prefix = Some("S".into());
            assert_eq!(prefix(&r).as_deref(), Some("S"));
            r.specs[0].prefix = None;

            r.llds.push(design("docs/intent/seg/y-design.md", " "));
            assert_eq!(
                prefix(&r).as_deref(),
                Some("A"),
                "a blank prefix is ignored"
            );

            r.llds.push(design("docs/intent/seg/z-design.md", "B"));
            assert_eq!(
                prefix(&r).as_deref(),
                Some("SEG"),
                "conflict falls back to the path"
            );

            r.llds = vec![design("docs/intent/other/x-design.md", "A")];
            assert_eq!(
                prefix(&r).as_deref(),
                Some("SEG"),
                "another folder does not apply"
            );
        }

        #[test]
        fn blank_declared_prefix_falls_back_to_the_path() {
            let r = repo(vec![file("docs/intent/auth/auth-specs.md", Some(" "))]);
            assert_eq!(owners(&r, "AUTH-001").len(), 1);
        }

        #[test]
        fn longest_prefix_wins() {
            let r = repo(vec![
                file("docs/intent/auth/auth-specs.md", None),
                file("docs/intent/auth/ui/ui-specs.md", None),
            ]);
            assert_eq!(
                owners(&r, "AUTH-UI-001"),
                vec![Path::new("/r/docs/intent/auth/ui/ui-specs.md")]
            );
            assert_eq!(
                owners(&r, "AUTH-001"),
                vec![Path::new("/r/docs/intent/auth/auth-specs.md")]
            );
        }

        #[test]
        fn ties_return_every_file_and_no_match_returns_none() {
            let r = repo(vec![
                file("docs/intent/auth/auth-specs.md", None),
                file("docs/intent/login/login-specs.md", Some("AUTH")),
            ]);
            assert_eq!(owners(&r, "AUTH-999").len(), 2);
            assert_eq!(owners(&r, "BILL-001"), Vec::<&Path>::new());
        }

        #[test]
        fn segment_spec_file_matches_by_file_name() {
            use crate::model::{SpecLine, SpecStatus};
            let mut auth = file("docs/intent/auth/auth-specs.md", None);
            let line = |id: &str, status| SpecLine {
                id: SpecId::parse(id).unwrap(),
                status,
                text: "t".into(),
                line: 1,
            };
            auth.specs = vec![
                line("AUTH-001", SpecStatus::Implemented),
                line("AUTH-002", SpecStatus::Open),
                line("AUTH-003", SpecStatus::Deferred),
                line("AUTH-004", SpecStatus::Implemented),
            ];
            let mut authz = file("docs/intent/authz/authz-specs.md", None);
            authz.specs = vec![line("AUTHZ-001", SpecStatus::Open)];
            let r = repo(vec![authz, auth]);
            let f = r.segment_spec_file("auth").unwrap();
            assert_eq!(f.path, Path::new("/r/docs/intent/auth/auth-specs.md"));
            let c = f.status_counts();
            assert_eq!((c.implemented, c.open, c.deferred), (2, 1, 1));
            assert!(r.segment_spec_file("billing").is_none());
        }

        fn with_llds(paths: &[&str]) -> LidRepo {
            let mut r = repo(vec![]);
            r.llds = paths
                .iter()
                .map(|p| crate::model::LldDoc {
                    prefix: None,
                    decisions_table: false,
                    path: PathBuf::from(p),
                    decisions: vec![],
                    spec_lines: vec![],
                })
                .collect();
            r
        }

        fn design_paths<'a>(r: &'a LidRepo, segment: &str) -> Vec<&'a Path> {
            r.segment_design_docs(segment)
                .into_iter()
                .map(|d| d.path.as_path())
                .collect()
        }

        #[test]
        fn segment_design_docs_match_by_exact_file_name() {
            let r = with_llds(&[
                "docs/intent/authz/authz-design.md",
                "docs/intent/api/auth/auth-design.md",
                "docs/intent/auth/notes.md",
            ]);
            assert_eq!(
                design_paths(&r, "auth"),
                vec![Path::new("docs/intent/api/auth/auth-design.md")]
            );
        }

        #[test]
        fn segment_design_docs_return_every_match_or_none() {
            let r = with_llds(&[
                "docs/intent/core/core-design.md",
                "docs/intent/x/core/core-design.md",
            ]);
            assert_eq!(
                design_paths(&r, "core"),
                vec![
                    Path::new("docs/intent/core/core-design.md"),
                    Path::new("docs/intent/x/core/core-design.md")
                ]
            );
            assert_eq!(design_paths(&r, "billing"), Vec::<&Path>::new());
        }

        #[test]
        fn prefix_needs_a_dash_boundary() {
            let r = repo(vec![file("docs/intent/auth/auth-specs.md", None)]);
            assert_eq!(owners(&r, "AUTHX-001"), Vec::<&Path>::new());
        }
    }
}
