//! Queries over a loaded project, shared by `lidc` and `lid-mcp` so the two
//! answer the same question the same way: which specs match a filter, which
//! files cite a spec, and what a set of changed files touches.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Component, Path, PathBuf};

use crate::LidRepo;
use serde::Serialize;

use crate::model::spec::{SpecFile, SpecLine, SpecStatus};
use crate::model::{SegmentId, SpecCitation, SpecId};

/// Why a query was refused. Every variant is bad input, not a broken project.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QueryError {
    #[error("segment not found: {0}")]
    UnknownSegment(String),
    #[error("spec not defined: {0}")]
    UnknownSpec(String),
    #[error("segment '{0}' has no specs file")]
    NoSpecsFile(String),
    #[error("segment '{0}' has no usable spec prefix")]
    NoPrefix(String),
    #[error("`next:` in {file} is `{value}`, not a whole number")]
    InvalidNext { file: String, value: String },
}

/// A filter over every spec line in the project. Every field that is set
/// must match; an empty query matches every spec.
#[derive(Debug, Clone, Default)]
pub struct SpecQuery {
    /// Only the specs in this segment's `<segment>-specs.md`.
    pub segment: Option<String>,
    /// Only IDs whose whole prefix ([`SpecId::prefix`]) is this one, so
    /// `TASK` matches `TASK-001` and not `TASK-TRACKER-001`.
    pub prefix: Option<String>,
    pub status: Option<SpecStatus>,
    /// Only these IDs. Each must be defined somewhere in the project.
    pub ids: Vec<SpecId>,
}

/// One spec line that matched, with the file that defines it.
#[derive(Debug, Clone, Copy)]
pub struct SpecHit<'r> {
    pub file: &'r SpecFile,
    pub spec: &'r SpecLine,
}

/// What a set of changed files touches. Serializes to the shape
/// `lidc --json impact` and `lid_impact` share.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Impact {
    /// One entry per input file that maps to something, in input order.
    pub files: Vec<FileImpact>,
    /// Every spec ID touched, cited or defined.
    pub specs: BTreeSet<SpecId>,
    /// Every segment touched directly.
    pub segments: BTreeSet<SegmentId>,
    /// Segments reached from `segments` that are not themselves in it.
    pub dependents: BTreeSet<SegmentId>,
    /// Input files that map to no spec and no segment, root-relative.
    pub unmapped: Vec<PathBuf>,
}

/// What one changed file touches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileImpact {
    /// Root-relative path.
    pub path: PathBuf,
    pub specs: BTreeSet<SpecId>,
    pub segments: BTreeSet<SegmentId>,
}

impl LidRepo {
    /// `path` as an absolute path under the root: stored paths may be either.
    fn absolute(&self, path: &Path) -> PathBuf {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        }
    }

    /// `path` relative to the root, whichever form it was stored or given in.
    /// A relative `path` is root-relative, never cwd-relative. An absolute
    /// path outside the root, or a relative one that climbs out of it, is
    /// returned unchanged.
    #[must_use]
    pub fn relative(&self, path: &Path) -> PathBuf {
        if path.is_absolute() {
            let canonical = path.canonicalize().ok();
            for candidate in [Some(path), canonical.as_deref()].into_iter().flatten() {
                if let Ok(rel) = candidate.strip_prefix(&self.root) {
                    return rel.to_path_buf();
                }
            }
            return path.to_path_buf();
        }
        // Lexically normalise `./a/../b` so it compares with stored paths.
        let mut out = PathBuf::new();
        for c in path.components() {
            match c {
                Component::CurDir => {}
                Component::ParentDir => {
                    if !out.pop() {
                        return path.to_path_buf();
                    }
                }
                other => out.push(other),
            }
        }
        out
    }

    /// `path` as every lidc and lid-mcp output gives it: relative to the
    /// root and `/`-separated on every OS. An absolute path outside the
    /// root keeps its own form, with `/` separators.
    #[must_use]
    pub fn display_path(&self, path: &Path) -> String {
        self.relative(path).to_string_lossy().replace('\\', "/")
    }

    /// Whether `segment` is registered in `index.yaml`.
    #[must_use]
    pub fn has_segment(&self, segment: &str) -> bool {
        self.index.arrows.keys().any(|id| id.as_ref() == segment)
    }

    /// Whether some spec file defines `id`.
    #[must_use]
    pub fn is_defined(&self, id: &SpecId) -> bool {
        self.specs
            .iter()
            .any(|f| f.specs.iter().any(|s| s.id == *id))
    }

    /// The spec lines `query` selects, in file order.
    ///
    /// # Errors
    /// [`QueryError::UnknownSegment`] when the segment is not in the index,
    /// [`QueryError::NoSpecsFile`] when it has no `<segment>-specs.md`, so a
    /// missing file is not mistaken for one with no matching specs, and
    /// [`QueryError::UnknownSpec`] when one of `query.ids` is not defined.
    pub fn specs_matching(&self, query: &SpecQuery) -> Result<Vec<SpecHit<'_>>, QueryError> {
        let files: Vec<&SpecFile> = match query.segment.as_deref() {
            None => self.specs.iter().collect(),
            Some(seg) => {
                if !self.has_segment(seg) {
                    return Err(QueryError::UnknownSegment(seg.to_owned()));
                }
                let file = self
                    .segment_spec_file(seg)
                    .ok_or_else(|| QueryError::NoSpecsFile(seg.to_owned()))?;
                vec![file]
            }
        };
        if let Some(missing) = query.ids.iter().find(|id| !self.is_defined(id)) {
            return Err(QueryError::UnknownSpec(missing.to_string()));
        }
        Ok(files
            .into_iter()
            .flat_map(|file| file.specs.iter().map(move |spec| SpecHit { file, spec }))
            .filter(|h| query.status.is_none_or(|s| h.spec.status == s))
            .filter(|h| {
                query
                    .prefix
                    .as_deref()
                    .is_none_or(|p| h.spec.id.prefix() == Some(p))
            })
            .filter(|h| query.ids.is_empty() || query.ids.contains(&h.spec.id))
            .collect())
    }

    /// Every citation of any of `ids` from any file, in `(file, line)` order.
    #[must_use]
    pub fn references(&self, ids: &[SpecId]) -> Vec<&SpecCitation> {
        self.citations
            .iter()
            .filter(|c| ids.contains(&c.id))
            .collect()
    }

    /// The next ID for `segment` and the specs file it belongs in, as
    /// `lid_add_spec` would assign it. Reads only.
    ///
    /// # Errors
    /// When the segment is unknown, has no specs file, no usable prefix, or a
    /// `next:` that is not a whole number.
    pub fn next_spec_id_for(&self, segment: &str) -> Result<(SpecId, &SpecFile), QueryError> {
        if !self.has_segment(segment) {
            return Err(QueryError::UnknownSegment(segment.to_owned()));
        }
        let file = self
            .segment_spec_file(segment)
            .ok_or_else(|| QueryError::NoSpecsFile(segment.to_owned()))?;
        let text = std::fs::read_to_string(self.root.join(&file.path)).unwrap_or_default();
        if let Err(value) = crate::spec_ids::recorded_next(&text) {
            return Err(QueryError::InvalidNext {
                file: file.path.display().to_string(),
                value,
            });
        }
        let id = self
            .next_spec_id(file)
            .ok_or_else(|| QueryError::NoPrefix(segment.to_owned()))?;
        Ok((id, file))
    }

    /// The registered segments a specs file or design doc belongs to: in
    /// a schema-1 project every segment whose arrow doc lists it under
    /// `### EARS` or `### LLD`, then by its `<segment>-specs.md` or
    /// `<segment>-design.md` file name.
    fn segments_of_intent_file(&self, path: &Path, suffix: &str) -> BTreeSet<SegmentId> {
        let listing = self.segments_listing(path);
        if !listing.is_empty() {
            return listing;
        }
        let Some(stem) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(suffix))
        else {
            return BTreeSet::new();
        };
        self.index
            .arrows
            .keys()
            .filter(|id| id.as_ref() == stem)
            .cloned()
            .collect()
    }

    /// In a schema-1 project, every segment whose arrow doc lists `path`
    /// under `### EARS` or `### LLD`, else the segment `path` is named after
    /// as `docs/specs/<seg>.md` or `docs/llds/<seg>.md`.
    fn segments_listing(&self, path: &Path) -> BTreeSet<SegmentId> {
        if self.layout() != crate::repo::Layout::Flat {
            return BTreeSet::new();
        }
        let file = self.absolute(path);
        let arrows = self.root.join("docs").join("arrows");
        let listed: BTreeSet<SegmentId> = self
            .index
            .arrows
            .iter()
            .filter_map(|(id, seg)| {
                let doc_path = arrows.join(&seg.detail);
                let doc = self
                    .arrow_docs
                    .iter()
                    .find(|d| self.absolute(&d.path) == doc_path)?;
                doc.references
                    .ears
                    .iter()
                    .chain(&doc.references.lld)
                    .filter_map(|raw| crate::parse::markdown::arrow_ref_path(raw))
                    .any(|rel| self.root.join(rel) == file)
                    .then(|| id.clone())
            })
            .collect();
        if !listed.is_empty() {
            return listed;
        }
        let docs = self.root.join("docs");
        self.index
            .arrows
            .keys()
            .filter(|id| {
                let name = format!("{id}.md");
                ["specs", "llds"]
                    .iter()
                    .any(|kind| docs.join(kind).join(&name) == file)
            })
            .cloned()
            .collect()
    }

    /// The segments whose specs file defines `id`.
    fn segments_defining(&self, id: &SpecId) -> BTreeSet<SegmentId> {
        self.specs
            .iter()
            .filter(|f| f.specs.iter().any(|s| s.id == *id))
            .flat_map(|f| self.segments_of_intent_file(&f.path, "-specs.md"))
            .collect()
    }

    /// Map changed files to the specs and segments they touch, then to the
    /// segments that depend on those: the targets of their `blocks` and
    /// `children` edges, and the segments that list them in `blockedBy`.
    /// One hop, or every hop with `transitive`.
    ///
    /// A code or test file touches the specs it cites. A specs file touches
    /// the specs it defines. A specs file, design doc or arrow doc touches its
    /// segment (in a schema-1 project, every segment whose arrow doc lists
    /// it), and a cited spec touches the segments that define it.
    #[must_use]
    pub fn impact(&self, files: &[PathBuf], transitive: bool) -> Impact {
        let mut out = Impact::default();
        for given in files {
            let rel = self.relative(given);
            let abs = self.absolute(&rel);
            let mut specs = BTreeSet::new();
            let mut segments = BTreeSet::new();

            for c in &self.citations {
                if c.kind.is_source_reference() && self.absolute(&c.file) == abs {
                    specs.insert(c.id.clone());
                }
            }
            for f in &self.specs {
                if self.absolute(&f.path) == abs {
                    specs.extend(f.specs.iter().map(|s| s.id.clone()));
                    segments.extend(self.segments_of_intent_file(&f.path, "-specs.md"));
                }
            }
            for d in &self.llds {
                if self.absolute(&d.path) == abs {
                    segments.extend(self.segments_of_intent_file(&d.path, "-design.md"));
                }
            }
            let arrows = self.root.join("docs").join("arrows");
            for (id, seg) in &self.index.arrows {
                if arrows.join(&seg.detail) == abs {
                    segments.insert(id.clone());
                }
            }
            for id in &specs {
                segments.extend(self.segments_defining(id));
            }

            if specs.is_empty() && segments.is_empty() {
                out.unmapped.push(rel);
                continue;
            }
            out.specs.extend(specs.iter().cloned());
            out.segments.extend(segments.iter().cloned());
            out.files.push(FileImpact {
                path: rel,
                specs,
                segments,
            });
        }
        out.dependents = self.dependents_of(&out.segments, transitive);
        out
    }

    /// The segments that depend on `from`, excluding `from` itself.
    fn dependents_of(&self, from: &BTreeSet<SegmentId>, transitive: bool) -> BTreeSet<SegmentId> {
        let mut edges: BTreeMap<&SegmentId, BTreeSet<&SegmentId>> = BTreeMap::new();
        for (id, seg) in &self.index.arrows {
            let out = edges.entry(id).or_default();
            out.extend(seg.blocks.iter());
            out.extend(seg.children.iter());
            for upstream in &seg.blocked_by {
                edges.entry(upstream).or_default().insert(id);
            }
        }
        let mut reached = BTreeSet::new();
        let mut queue: VecDeque<(&SegmentId, usize)> = from.iter().map(|s| (s, 0)).collect();
        let mut seen: BTreeSet<&SegmentId> = from.iter().collect();
        while let Some((seg, depth)) = queue.pop_front() {
            if !transitive && depth == 1 {
                continue;
            }
            for next in edges.get(seg).into_iter().flatten() {
                if seen.insert(next) {
                    reached.insert((*next).clone());
                    queue.push_back((next, depth + 1));
                }
            }
        }
        reached
    }
}
