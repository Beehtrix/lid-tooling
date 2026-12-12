//! Edits to a LID project on disk: segments in `docs/arrows/index.yaml` and
//! spec lines in spec files.
//!
//! Every operation patches the file text rather than round-tripping it
//! through the model, so comments and formatting survive. Operations are
//! synchronous and take a loaded [`LidRepo`] for validation and path lookup;
//! they read the current file from disk (never the repo snapshot, which may be
//! stale), write it back atomically, and return the human-readable message a
//! host shows as a banner. Callers reload the repo afterwards.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;

use crate::model::{ParseStatusError, SegmentId, SpecId, SpecStatus, Status};
use crate::parse::markdown;
use crate::{LidRepo, scaffold};

/// Why an edit was refused or failed.
///
/// All variants but [`EditError::Io`] are validation failures: the project is
/// left untouched.
#[derive(Debug, thiserror::Error)]
pub enum EditError {
    #[error("invalid segment id: {0}")]
    InvalidSegmentId(String),
    #[error("invalid spec id: {0}")]
    InvalidSpecId(String),
    #[error("invalid status: {0}")]
    InvalidStatus(String),
    #[error("invalid detail path: {0}")]
    InvalidDetail(String),
    #[error("no section named {0:?} in the specs file")]
    SectionNotFound(String),
    #[error("invalid spec text: {0}")]
    InvalidSpecText(String),
    #[error("the specs file's next: value {0:?} is not a whole number")]
    InvalidNext(String),
    #[error("invalid relation: {0}")]
    InvalidRelation(String),
    #[error("malformed index.yaml: {0}")]
    InvalidIndex(String),
    #[error("segment already exists: {0}")]
    DuplicateSegment(String),
    #[error("spec already exists: {0}")]
    DuplicateSpec(String),
    /// Scaffolding writes the schema-2 `docs/intent/` tree, which a
    /// schema-1 project does not use.
    #[error("{0} needs a schema_version 2 project; migrate this one with LID's /update-lid")]
    NeedsSchema2(&'static str),
    #[error("segment not found: {0}")]
    SegmentNotFound(String),
    #[error("spec not found: {0}")]
    SpecNotFound(String),
    #[error("no such connection between {segment} and {target}")]
    ConnectionNotFound { segment: String, target: String },
    #[error("spec ID {id} does not start with the specs file's prefix {prefix}")]
    PrefixMismatch { id: String, prefix: String },
    #[error("spec ID {id} belongs to {path} (prefix {prefix})")]
    OwnedByOtherFile {
        id: String,
        prefix: String,
        path: String,
    },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

impl From<ParseStatusError> for EditError {
    fn from(e: ParseStatusError) -> Self {
        Self::InvalidStatus(e.0)
    }
}

/// Input of [`add_segment`].
#[derive(Debug, Clone)]
pub struct AddSegment {
    pub segment_id: SegmentId,
    pub status: Status,
    /// Path of the detail document relative to `docs/arrows/`.
    pub detail: String,
    pub blocks: Vec<SegmentId>,
    pub children: Vec<SegmentId>,
    /// Spec-ID prefix; derived from the path when absent.
    pub spec_prefix: Option<String>,
    pub parent: Option<SegmentId>,
}

/// Input of [`update_segment`]. `None` leaves a field alone; an empty string
/// or list clears it.
#[derive(Debug, Clone)]
pub struct UpdateSegment {
    pub segment_id: SegmentId,
    pub status: Option<Status>,
    pub next: Option<String>,
    pub drift: Option<String>,
    pub blocks: Option<Vec<SegmentId>>,
    pub children: Option<Vec<SegmentId>>,
    pub parent: Option<String>,
}

/// One side of a connection between two segments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionKind {
    Blocks,
    BlockedBy,
    Children,
    Parent,
}

// ── operations ───────────────────────────────────────────────────────────────

/// Add a segment to `index.yaml`, keep parent/children consistent on both
/// sides, and scaffold the arrow doc and intent files that do not exist yet.
///
/// Files are scaffolded before `index.yaml` is written, so a scaffold failure
/// leaves the index unchanged.
///
/// # Errors
/// [`EditError::DuplicateSegment`] when the segment exists,
/// [`EditError::InvalidDetail`] when `detail` leaves the repo,
/// [`EditError::SegmentNotFound`] when the parent or a child is not in
/// `index.yaml`, or [`EditError::Io`].
pub fn add_segment(repo: &LidRepo, input: &AddSegment) -> Result<String, EditError> {
    if repo.layout() == crate::repo::Layout::Flat {
        return Err(EditError::NeedsSchema2("adding a segment"));
    }
    let seg = input.segment_id.as_str();
    if repo.index.arrows.contains_key(&input.segment_id) {
        return Err(EditError::DuplicateSegment(seg.to_owned()));
    }
    check_detail(&repo.root, &input.detail)?;
    let parent = input.parent.as_ref().map(SegmentId::as_str);
    if parent == Some(seg) || input.children.iter().any(|c| c.as_str() == seg) {
        return Err(EditError::InvalidRelation(format!(
            "{seg} cannot be its own parent or child"
        )));
    }
    if let Some(p) = parent
        && input.children.iter().any(|c| c.as_str() == p)
    {
        return Err(EditError::InvalidRelation(format!(
            "{p} cannot be both parent and child of {seg}"
        )));
    }
    let spec_prefix = input
        .spec_prefix
        .clone()
        .unwrap_or_else(|| scaffold::path_derived_prefix(parent, seg));

    let index_path = index_path(&repo.root);
    let mut text = Text::parse(&std::fs::read_to_string(&index_path)?);
    text.insert_segment(|si, fi| {
        build_segment_block_indented(
            seg,
            input.status.as_str(),
            &input.detail,
            &input.blocks,
            &input.children,
            parent,
            (si, fi),
        )
    })?;

    if let Some(p) = parent {
        let mut siblings = text.list(p, "children")?;
        if !siblings.iter().any(|c| c == seg) {
            siblings.push(seg.to_owned());
        }
        text.set_list(p, "children", &siblings)?;
    }
    for child in &input.children {
        let c = child.as_str();
        if let Some(old) = text.scalar(c, "parent")?
            && old != seg
            && text.has_segment(&old)
        {
            let rest: Vec<String> = text
                .list(&old, "children")?
                .into_iter()
                .filter(|i| i != c)
                .collect();
            text.set_list(&old, "children", &rest)?;
        }
        text.set_scalar(c, "parent", Some(seg))?;
    }

    let rendered = text.render_checked(&index_path)?;
    scaffold::scaffold_arrow_doc(&repo.root, &input.detail, seg, parent)?;
    scaffold::scaffold_intent_dir(&repo.root, parent, seg, &spec_prefix)?;
    ensure_within(&repo.root, &index_path)?;
    atomic_write(&index_path, &rendered)?;

    Ok(format!("added segment {seg} (prefix: {spec_prefix})"))
}

/// Patch the given fields of an existing segment. `parent` and `children`
/// are kept two-sided: the other segment's side is updated too.
///
/// # Errors
/// [`EditError::SegmentNotFound`] when the segment, the parent or a child is
/// not in `index.yaml`, [`EditError::InvalidSegmentId`] for a bad `parent`,
/// [`EditError::InvalidRelation`] for a self-link or a child that is also the
/// parent, or [`EditError::Io`].
pub fn update_segment(repo: &LidRepo, input: &UpdateSegment) -> Result<String, EditError> {
    let seg = input.segment_id.as_str();
    if !repo.index.arrows.contains_key(&input.segment_id) {
        return Err(EditError::SegmentNotFound(seg.to_owned()));
    }
    let index_path = index_path(&repo.root);
    let mut text = Text::parse(&std::fs::read_to_string(&index_path)?);

    if let Some(status) = input.status {
        text.set_scalar(seg, "status", Some(status.as_str()))?;
    }
    if let Some(n) = &input.next {
        text.set_scalar(seg, "next", non_empty(n))?;
    }
    if let Some(d) = &input.drift {
        text.set_scalar(seg, "drift", non_empty(d))?;
    }
    if let Some(b) = &input.blocks {
        text.set_list(seg, "blocks", &ids_to_strings(b))?;
    }
    if let Some(p) = &input.parent {
        set_parent(&mut text, &input.segment_id, non_empty(p))?;
    }
    // After set_parent, so a child that is also the new parent is caught.
    if let Some(c) = &input.children {
        set_children(&mut text, seg, c)?;
    }

    ensure_within(&repo.root, &index_path)?;
    atomic_write(&index_path, &text.render_checked(&index_path)?)?;
    Ok(format!("updated segment {seg}"))
}

/// Remove a connection from both sides: `blocks`/`blockedBy` as a pair, and
/// `children`/`parent` as a pair. Only a side that actually holds the link is
/// patched, and the remaining items come from the file, not the repo snapshot.
///
/// # Errors
/// [`EditError::SegmentNotFound`] when `segment` is not in `index.yaml`,
/// [`EditError::ConnectionNotFound`] when neither side holds the link, or
/// [`EditError::Io`].
pub fn remove_connection(
    repo: &LidRepo,
    kind: ConnectionKind,
    segment: &SegmentId,
    target: &SegmentId,
) -> Result<String, EditError> {
    let (s, t) = (segment.as_str(), target.as_str());
    let index_path = index_path(&repo.root);
    let mut text = Text::parse(&std::fs::read_to_string(&index_path)?);
    text.segment_bounds(s)?;

    let mut removed = false;
    match kind {
        ConnectionKind::Blocks | ConnectionKind::BlockedBy => {
            let (own, other) = if kind == ConnectionKind::Blocks {
                ("blocks", "blockedBy")
            } else {
                ("blockedBy", "blocks")
            };
            removed |= text.remove_from_list(s, own, t)?;
            removed |= text.remove_from_list(t, other, s)?;
        }
        ConnectionKind::Children => {
            removed |= text.remove_from_list(s, "children", t)?;
            if text.has_segment(t) && text.scalar(t, "parent")?.as_deref() == Some(s) {
                text.set_scalar(t, "parent", None)?;
                removed = true;
            }
        }
        ConnectionKind::Parent => {
            if text.scalar(s, "parent")?.as_deref() == Some(t) {
                text.set_scalar(s, "parent", None)?;
                removed = true;
            }
            removed |= text.remove_from_list(t, "children", s)?;
        }
    }
    if !removed {
        return Err(EditError::ConnectionNotFound {
            segment: s.to_owned(),
            target: t.to_owned(),
        });
    }

    ensure_within(&repo.root, &index_path)?;
    atomic_write(&index_path, &text.render_checked(&index_path)?)?;
    Ok(format!("removed connection {s} -> {t}"))
}

/// What [`add_spec_in`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedSpec {
    /// The banner text: which spec was added to which file.
    pub action: String,
    /// Set when the ID is below the file's `next:` high-water mark. `next:`
    /// is advisory, so filling a gap is allowed, but a number below it may
    /// have been issued before and deleted.
    pub warning: Option<String>,
}

/// Append a spec line (status open) to the segment's spec file, creating the
/// file with `prefix:` frontmatter when it does not exist. The message ends
/// with the warning of [`AddedSpec::warning`] when there is one.
///
/// # Errors
/// [`EditError::DuplicateSpec`], [`EditError::InvalidSpecText`] for empty or
/// multi-line text, [`EditError::PrefixMismatch`] when the file declares a
/// prefix the ID does not start with, [`EditError::InvalidNext`] when its
/// `next:` mark is not a whole number, or [`EditError::Io`].
pub fn add_spec(
    repo: &LidRepo,
    segment: &SegmentId,
    spec_id: &SpecId,
    text: &str,
) -> Result<String, EditError> {
    let added = add_spec_in(repo, segment, spec_id, text, None)?;
    Ok(match added.warning {
        Some(w) => format!("{} (warning: {w})", added.action),
        None => added.action,
    })
}

/// [`add_spec`], placing the line at the end of the `section` heading's specs
/// when one is given rather than at the end of the file.
///
/// The segment must be registered in `index.yaml`, and the ID must start with
/// the specs file's effective prefix, the one `lid_next_spec_id` uses: its
/// declared `prefix:`, else its design doc's, else its folder's. A file with
/// none of them (the flat layout) expects the prefix its existing specs use,
/// and a new file accepts the ID's own prefix. An ID below the file's
/// `next:` is added with a warning in the result.
///
/// # Errors
/// As [`add_spec`], plus [`EditError::SegmentNotFound`] for a segment not in
/// the index, [`EditError::OwnedByOtherFile`] for an ID whose longest
/// matching prefix belongs to another specs file,
/// [`EditError::SectionNotFound`] for an unknown `section`, and
/// [`EditError::NeedsSchema2`] when a schema-1 segment has no spec file.
pub fn add_spec_in(
    repo: &LidRepo,
    segment: &SegmentId,
    spec_id: &SpecId,
    text: &str,
    section: Option<&str>,
) -> Result<AddedSpec, EditError> {
    if text.trim().is_empty() {
        return Err(EditError::InvalidSpecText("text is empty".to_owned()));
    }
    if text.contains(['\n', '\r']) {
        return Err(EditError::InvalidSpecText(
            "text must be a single line".to_owned(),
        ));
    }
    if !repo.index.arrows.contains_key(segment) {
        return Err(EditError::SegmentNotFound(segment.as_str().to_owned()));
    }
    if repo
        .specs
        .iter()
        .flat_map(|sf| sf.specs.iter())
        .any(|sl| sl.id == *spec_id)
    {
        return Err(EditError::DuplicateSpec(spec_id.as_str().to_owned()));
    }

    // An existing file's effective prefix, the one `lid_next_spec_id` and
    // `spec-id-format` use: its declared `prefix:`, else its design doc's,
    // else its folder's. Only a file with none of them (the flat layout)
    // falls back to the prefix its specs already use. A new file takes the
    // ID's own prefix.
    let (path, expected) = if let Some(sf) = repo.segment_spec_file(segment.as_str()) {
        let expected = repo.effective_prefix(sf).or_else(|| {
            let ids: Vec<SpecId> = sf.specs.iter().map(|s| s.id.clone()).collect();
            (!ids.is_empty())
                .then(|| crate::spec_ids::infer_file_prefix(None, None, &ids, &repo.root, &sf.path))
                .flatten()
        });
        (repo.root.join(&sf.path), expected)
    } else if repo.layout() == crate::repo::Layout::Flat {
        return Err(EditError::NeedsSchema2("creating a spec file"));
    } else {
        (new_spec_path(repo, segment), None)
    };
    if let Some(prefix) = &expected
        && !spec_id.as_str().starts_with(&format!("{prefix}-"))
    {
        return Err(EditError::PrefixMismatch {
            id: spec_id.as_str().to_owned(),
            prefix: prefix.clone(),
        });
    }
    // `TASK-TRACKER-002` starts with `TASK-` but belongs to the file whose
    // prefix is the longest match, `TASK-TRACKER`.
    let owners = repo.spec_files_owning(spec_id);
    if let Some(owner) = owners.first()
        && !owners.iter().any(|f| repo.root.join(&f.path) == path)
    {
        return Err(EditError::OwnedByOtherFile {
            id: spec_id.as_str().to_owned(),
            prefix: repo.effective_prefix(owner).unwrap_or_default(),
            path: owner
                .path
                .strip_prefix(&repo.root)
                .unwrap_or(&owner.path)
                .display()
                .to_string(),
        });
    }

    // `next:` is advisory: an ID below it is added, with a warning. A mark
    // that is not a whole number is refused when the line is written.
    let floor = if path.exists() {
        crate::spec_ids::recorded_next(&std::fs::read_to_string(&path)?)
            .ok()
            .flatten()
    } else {
        None
    };
    let number = spec_id
        .as_str()
        .rsplit_once('-')
        .and_then(|(_, n)| n.parse::<u64>().ok());
    let warning = match (floor, number) {
        (Some(floor), Some(n)) if n < floor => Some(format!(
            "{} is below the file's `next: {floor}`; numbers below it were issued before, so this one may be a deleted spec's ID",
            spec_id.as_str()
        )),
        _ => None,
    };

    let prefix = derive_prefix_from_id(spec_id.as_str());
    ensure_within(&repo.root, &path)?;
    append_spec_line(&path, spec_id, text, prefix.as_deref(), section)?;
    Ok(AddedSpec {
        action: format!("added spec {} to {}", spec_id.as_str(), path.display()),
        warning,
    })
}

/// Set a spec's status marker, locating the spec by ID in whichever file
/// defines it.
///
/// # Errors
/// [`EditError::SpecNotFound`] or [`EditError::Io`].
pub fn set_spec_status(
    repo: &LidRepo,
    spec_id: &SpecId,
    status: SpecStatus,
) -> Result<String, EditError> {
    let not_found = || EditError::SpecNotFound(spec_id.as_str().to_owned());
    let file = repo
        .specs
        .iter()
        .find(|sf| sf.specs.iter().any(|sl| sl.id == *spec_id))
        .ok_or_else(not_found)?;
    let path = repo.root.join(&file.path);
    let content = std::fs::read_to_string(&path)?;
    let updated =
        markdown::update_spec_status_in_text(&content, spec_id, status).ok_or_else(not_found)?;
    ensure_within(&repo.root, &path)?;
    atomic_write(&path, &updated)?;
    Ok(format!("updated {} to {status}", spec_id.as_str()))
}

// ── file helpers ─────────────────────────────────────────────────────────────

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A temp path next to `path`, unique per process and call so concurrent
/// writers (other processes included) never share a temp file.
fn temp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!(".{name}.{}.{n}.tmp", std::process::id()))
}

/// Refuse to write `target` unless it resolves inside `root`.
///
/// The nearest existing ancestor of `target` is canonicalised, so a
/// symlinked `docs/intent` or segment folder that leads out of the project
/// is caught before any directory is created or file written.
///
/// # Errors
/// `PermissionDenied` when `target` would land outside `root`, or the I/O
/// error from canonicalising.
pub fn ensure_within(root: &Path, target: &Path) -> Result<(), std::io::Error> {
    let root = root.canonicalize()?;
    let mut existing = target;
    // `symlink_metadata`, not `exists`: a dangling symlink is an entry, and
    // writing to it would create its target wherever it points.
    while std::fs::symlink_metadata(existing).is_err() {
        match existing.parent() {
            Some(p) => existing = p,
            None => break,
        }
    }
    let resolved = match existing.canonicalize() {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && existing.is_symlink() => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("{} is a symlink to a missing path", existing.display()),
            ));
        }
        Err(e) => return Err(e),
    };
    let Ok(inside) = resolved.strip_prefix(&root) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{} resolves outside the project", target.display()),
        ));
    };
    // A rename onto a link to `.env` would leave a visible copy of it behind.
    if inside
        .components()
        .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{} resolves to a hidden file", target.display()),
        ));
    }
    Ok(())
}

/// Write `content` to `path` via a unique sibling temp file and a rename, so a
/// reader never sees a half-written file.
///
/// # Errors
/// Any I/O error from the write or rename.
pub fn atomic_write(path: &Path, content: &str) -> Result<(), std::io::Error> {
    let tmp = temp_path(path);
    std::fs::write(&tmp, content)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        // Best effort: the rename error is the one worth reporting.
        let _ = std::fs::remove_file(&tmp);
    })
}

fn index_path(root: &Path) -> PathBuf {
    root.join("docs").join("arrows").join("index.yaml")
}

fn non_empty(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}

fn ids_to_strings(ids: &[SegmentId]) -> Vec<String> {
    ids.iter().map(|i| i.as_str().to_owned()).collect()
}

/// Point `segment` at `new` as its parent (or clear it), moving it between the
/// old and new parent's `children` so both sides agree.
fn set_parent(text: &mut Text, segment: &SegmentId, new: Option<&str>) -> Result<(), EditError> {
    let seg = segment.as_str();
    if let Some(n) = new {
        SegmentId::parse(n).map_err(|_| EditError::InvalidSegmentId(n.to_owned()))?;
        if n == seg {
            return Err(EditError::InvalidRelation(format!(
                "{seg} cannot be its own parent"
            )));
        }
        if !text.has_segment(n) {
            return Err(EditError::SegmentNotFound(n.to_owned()));
        }
    }
    if let Some(old) = text.scalar(seg, "parent")? {
        text.remove_from_list(&old, "children", seg)?;
    }
    if let Some(n) = new {
        let mut siblings = text.list(n, "children")?;
        if !siblings.iter().any(|c| c == seg) {
            siblings.push(seg.to_owned());
            text.set_list(n, "children", &siblings)?;
        }
    }
    text.set_scalar(seg, "parent", new)
}

/// Replace `segment`'s `children` with `new`, keeping each child's `parent`
/// in step: removed children lose `parent: segment`, added ones leave their
/// old parent's `children` and point at `segment`.
fn set_children(text: &mut Text, seg: &str, new: &[SegmentId]) -> Result<(), EditError> {
    let parent = text.scalar(seg, "parent")?;
    for child in new {
        let c = child.as_str();
        if c == seg {
            return Err(EditError::InvalidRelation(format!(
                "{seg} cannot be its own child"
            )));
        }
        if parent.as_deref() == Some(c) {
            return Err(EditError::InvalidRelation(format!(
                "{c} cannot be both parent and child of {seg}"
            )));
        }
        if !text.has_segment(c) {
            return Err(EditError::SegmentNotFound(c.to_owned()));
        }
    }
    for old in text.list(seg, "children")? {
        if !new.iter().any(|c| c.as_str() == old)
            && text.has_segment(&old)
            && text.scalar(&old, "parent")?.as_deref() == Some(seg)
        {
            text.set_scalar(&old, "parent", None)?;
        }
    }
    for child in new {
        let c = child.as_str();
        if let Some(old) = text.scalar(c, "parent")?
            && old != seg
        {
            text.remove_from_list(&old, "children", c)?;
        }
        text.set_scalar(c, "parent", Some(seg))?;
    }
    text.set_list(seg, "children", &ids_to_strings(new))
}

/// Reject a `detail` that is empty, absolute, or resolves (lexically, from
/// `docs/arrows/`) outside `docs/`. `../intent/...` stays allowed.
fn check_detail(root: &Path, detail: &str) -> Result<(), EditError> {
    let bad = |why: &str| EditError::InvalidDetail(format!("{detail:?}: {why}"));
    if detail.is_empty() {
        return Err(bad("empty"));
    }
    let mut resolved = root.join("docs").join("arrows");
    for c in Path::new(detail).components() {
        match c {
            Component::Normal(n) => resolved.push(n),
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::RootDir | Component::Prefix(_) => return Err(bad("must be relative")),
        }
    }
    let docs = root.join("docs");
    if resolved == docs || !resolved.starts_with(&docs) {
        return Err(bad("must resolve under docs/"));
    }
    Ok(())
}

/// Where a segment's spec file goes when none exists: under the parent's
/// intent folder for a nested segment, else at the flat top level.
fn new_spec_path(repo: &LidRepo, segment: &SegmentId) -> PathBuf {
    let seg = segment.as_str();
    let intent = repo.root.join("docs").join("intent");
    let dir = match repo
        .index
        .arrows
        .get(segment)
        .and_then(|s| s.parent.as_ref())
    {
        Some(p) => intent.join(p.as_str()).join(seg),
        None => intent.join(seg),
    };
    dir.join(format!("{seg}-specs.md"))
}

fn append_spec_line(
    path: &Path,
    spec_id: &SpecId,
    text: &str,
    prefix: Option<&str>,
    section: Option<&str>,
) -> Result<(), EditError> {
    if path.exists() {
        let mut existing = std::fs::read_to_string(path)?;
        let backticks = markdown::spec_line_matches(&existing)
            .next()
            .is_some_and(|(_, m)| m.backticks);
        let line = markdown::render_spec_line_as(spec_id, SpecStatus::Open, text, backticks) + "\n";
        if !existing.ends_with('\n') {
            existing.push('\n');
        }
        let updated = match section {
            None => existing + &line,
            Some(name) => insert_in_section(&existing, name, &line)
                .ok_or_else(|| EditError::SectionNotFound(name.to_owned()))?,
        };
        atomic_write(path, &raise_next(updated, spec_id)?)?;
        Ok(())
    } else {
        if let Some(name) = section {
            return Err(EditError::SectionNotFound(name.to_owned()));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let seg = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("segment")
            .trim_end_matches("-specs");
        let frontmatter = prefix.map_or(String::new(), |p| format!("---\nprefix: {p}\n---\n\n"));
        let line = markdown::render_spec_line(spec_id, SpecStatus::Open, text);
        atomic_write(path, &format!("{frontmatter}# {seg} specs\n\n{line}\n"))?;
        Ok(())
    }
}

/// `text` with `line` inserted after the last spec line under the heading
/// named `name`, or right after the heading when it has none. The section
/// ends at the next heading of the same or a higher level. Headings and spec
/// lines inside fenced code blocks and HTML comments do not count.
fn insert_in_section(text: &str, name: &str, line: &str) -> Option<String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let hidden = markdown::hidden_lines(crate::parse::strip_bom(text));
    let specs: Vec<usize> = markdown::spec_line_matches(text).map(|(i, _)| i).collect();
    let level = |i: usize| {
        if hidden.get(i).copied().unwrap_or(false) {
            return None;
        }
        let t = lines[i].trim_end();
        let hashes = t.len() - t.trim_start_matches('#').len();
        (hashes > 0 && t[hashes..].starts_with(' ')).then_some(hashes)
    };
    let (start, depth) = (0..lines.len()).find_map(|i| {
        let d = level(i)?;
        (lines[i].trim_end()[d..].trim() == name.trim()).then_some((i, d))
    })?;
    let end = (start + 1..lines.len())
        .find(|&i| level(i).is_some_and(|d| d <= depth))
        .unwrap_or(lines.len());
    let at = specs
        .iter()
        .rev()
        .find(|&&i| i > start && i < end)
        .map_or(start + 1, |&i| i + 1);
    let mut out: String = lines[..at].concat();
    if at == start + 1 {
        out.push('\n');
    }
    out.push_str(line);
    out.push_str(&lines[at..].concat());
    Some(out)
}

/// `text` with its `next:` frontmatter mark, when it has one, raised above
/// the number of `spec_id`, so the ID is never offered again after a deletion.
fn raise_next(text: String, spec_id: &SpecId) -> Result<String, EditError> {
    let Some((idx, next_line)) =
        markdown::raised_next_line(&text, spec_id).map_err(EditError::InvalidNext)?
    else {
        return Ok(text);
    };
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if i == idx {
            out.push_str(&next_line);
            out.push_str(&line[line.trim_end_matches(['\n', '\r']).len()..]);
        } else {
            out.push_str(line);
        }
    }
    Ok(out)
}

/// `AUTH-UI-042` -> `AUTH-UI`: everything before a trailing numeric component.
fn derive_prefix_from_id(spec_id: &str) -> Option<String> {
    let last = spec_id.rfind('-')?;
    let tail = &spec_id[last + 1..];
    (!tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()))
        .then(|| spec_id[..last].to_owned())
}

// ── index.yaml text model ────────────────────────────────────────────────────

/// `index.yaml` as lines, remembering its line ending so a CRLF file stays
/// CRLF. Segment headers are matched only inside the `arrows:` block, and a
/// field spans from its header line to the last line that belongs to its value
/// (block lists, block scalars, values on the following line). Comment-only
/// lines never end a block, indentation is detected from the file, and quoted
/// keys match like plain ones.
struct Text {
    lines: Vec<String>,
    crlf: bool,
}

/// Where a segment sits: its header line, the end (exclusive) of its fields,
/// and the indent its fields use.
#[derive(Clone, Copy)]
struct SegBounds {
    header: usize,
    end: usize,
    field_indent: usize,
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn is_comment(line: &str) -> bool {
    line.trim_start().starts_with('#')
}

/// Split a `key: rest` line (already without indent) into the unquoted key
/// and the text after the colon. `None` when the line is not a mapping entry.
fn key_of(trimmed: &str) -> Option<(&str, &str)> {
    if let Some(q) = trimmed.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        let close = trimmed[1..].find(q)? + 1;
        let rest = trimmed[close + 1..].trim_start().strip_prefix(':')?;
        return Some((&trimmed[1..close], rest));
    }
    let bytes = trimmed.as_bytes();
    (0..bytes.len())
        .find(|&i| bytes[i] == b':' && bytes.get(i + 1).is_none_or(u8::is_ascii_whitespace))
        .map(|i| (trimmed[..i].trim_end(), &trimmed[i + 1..]))
}

/// A value with its trailing comment removed.
fn value_of(rest: &str) -> &str {
    let t = rest.trim();
    if t.starts_with('#') {
        ""
    } else {
        strip_comment(t)
    }
}

impl Text {
    fn parse(content: &str) -> Self {
        let crlf = content.contains("\r\n");
        let lines = content
            .split('\n')
            .map(|l| {
                if crlf {
                    l.strip_suffix('\r').unwrap_or(l).to_owned()
                } else {
                    l.to_owned()
                }
            })
            .collect();
        Self { lines, crlf }
    }

    fn render(&self) -> String {
        self.lines.join(if self.crlf { "\r\n" } else { "\n" })
    }

    /// The rendered text, refused unless `index.yaml`'s own loader accepts it,
    /// so a patch the line editor got wrong is never written.
    fn render_checked(&self, path: &Path) -> Result<String, EditError> {
        let out = self.render();
        crate::parse::yaml::load_from_str(&out, path)
            .map_err(|e| EditError::InvalidIndex(e.to_string()))?;
        Ok(out)
    }

    /// (header index, end exclusive) of the `arrows:` block. The block ends at
    /// the next unindented line that is neither blank nor a comment.
    fn arrows_bounds(&self) -> Result<(usize, usize), EditError> {
        let header = self
            .lines
            .iter()
            .position(|l| indent_of(l) == 0 && key_of(l).is_some_and(|(k, _)| k == "arrows"))
            .ok_or_else(|| EditError::InvalidIndex("no top-level `arrows:` key".to_owned()))?;
        let end = self.lines[header + 1..]
            .iter()
            .position(|l| !is_blank(l) && !is_comment(l) && indent_of(l) == 0)
            .map_or(self.lines.len(), |i| header + 1 + i);
        Ok((header, end))
    }

    fn arrows_is_empty_mapping(&self, header: usize) -> bool {
        key_of(&self.lines[header]).is_some_and(|(_, rest)| value_of(rest) == "{}")
    }

    /// Indent of segment headers: that of the first entry under `arrows:`.
    fn segment_indent(&self, header: usize, end: usize) -> Option<usize> {
        self.lines[header + 1..end]
            .iter()
            .find(|l| !is_blank(l) && !is_comment(l))
            .map(|l| indent_of(l))
            .filter(|&i| i > 0)
    }

    fn segment_bounds(&self, id: &str) -> Result<SegBounds, EditError> {
        let not_found = || EditError::SegmentNotFound(id.to_owned());
        let (arrows, arrows_end) = self.arrows_bounds()?;
        let sindent = self
            .segment_indent(arrows, arrows_end)
            .ok_or_else(not_found)?;
        let header = (arrows + 1..arrows_end)
            .find(|&i| {
                let l = &self.lines[i];
                !is_comment(l)
                    && indent_of(l) == sindent
                    && key_of(l.trim_start())
                        .is_some_and(|(k, rest)| k == id && value_of(rest).is_empty())
            })
            .ok_or_else(not_found)?;

        let mut bounds = SegBounds {
            header,
            end: header + 1,
            field_indent: sindent + 2,
        };
        let mut seen_field = false;
        for (i, l) in self
            .lines
            .iter()
            .enumerate()
            .take(arrows_end)
            .skip(header + 1)
        {
            if is_blank(l) {
                continue;
            }
            let ind = indent_of(l);
            if seen_field {
                // A comment at or left of the field indent is not part of a
                // value; deeper "comments" are block-scalar content.
                if is_comment(l) && ind <= bounds.field_indent {
                    continue;
                }
                if ind <= sindent {
                    break;
                }
            } else {
                if is_comment(l) {
                    continue;
                }
                if ind <= sindent {
                    break;
                }
                seen_field = true;
                bounds.field_indent = ind;
            }
            bounds.end = i + 1;
        }
        Ok(bounds)
    }

    fn has_segment(&self, id: &str) -> bool {
        self.segment_bounds(id).is_ok()
    }

    /// Line range of `field` inside a segment: its header line through the
    /// last line of its value.
    fn field_bounds(&self, b: SegBounds, field: &str) -> Option<(usize, usize)> {
        let fi = b.field_indent;
        let start = (b.header + 1..b.end).find(|&i| {
            let l = &self.lines[i];
            !is_comment(l)
                && indent_of(l) == fi
                && key_of(l.trim_start()).is_some_and(|(k, _)| k == field)
        })?;
        let mut last = start;
        for (i, l) in self.lines.iter().enumerate().take(b.end).skip(start + 1) {
            if is_blank(l) {
                continue;
            }
            let ind = indent_of(l);
            let block_item = ind == fi
                && l.trim_start()
                    .strip_prefix('-')
                    .is_some_and(|r| r.is_empty() || r.starts_with(' '));
            if ind > fi || block_item {
                last = i;
            } else if !is_comment(l) {
                break;
            }
        }
        Some((start, last + 1))
    }

    /// The raw value text of a field (header remainder plus continuation
    /// lines), or `None` when the field is absent.
    fn field_text(&self, id: &str, field: &str) -> Result<Option<String>, EditError> {
        let bounds = self.segment_bounds(id)?;
        Ok(self.field_bounds(bounds, field).map(|(s, e)| {
            let head = key_of(self.lines[s].trim_start()).map_or("", |(_, rest)| rest);
            let mut parts = vec![head.trim().to_owned()];
            parts.extend(self.lines[s + 1..e].iter().map(|l| l.trim().to_owned()));
            parts.join("\n")
        }))
    }

    fn list(&self, id: &str, field: &str) -> Result<Vec<String>, EditError> {
        Ok(self
            .field_text(id, field)?
            .map(|t| parse_list(&t))
            .unwrap_or_default())
    }

    fn scalar(&self, id: &str, field: &str) -> Result<Option<String>, EditError> {
        Ok(self
            .field_text(id, field)?
            .map(|t| unquote(strip_comment(t.trim())))
            .filter(|v| !v.is_empty()))
    }

    /// Replace the field's whole range with `field: value`, add it at the end
    /// of the segment when absent, or delete it when `value` is `None`.
    fn replace_field(
        &mut self,
        id: &str,
        field: &str,
        value: Option<String>,
    ) -> Result<(), EditError> {
        let bounds = self.segment_bounds(id)?;
        let line = value.map(|v| format!("{}{field}: {v}", " ".repeat(bounds.field_indent)));
        match (self.field_bounds(bounds, field), line) {
            (Some((s, e)), Some(l)) => {
                self.lines.splice(s..e, [l]);
            }
            (Some((s, e)), None) => {
                self.lines.drain(s..e);
            }
            (None, Some(l)) => self.lines.insert(bounds.end, l),
            (None, None) => {}
        }
        Ok(())
    }

    fn set_scalar(&mut self, id: &str, field: &str, value: Option<&str>) -> Result<(), EditError> {
        self.replace_field(id, field, value.map(yaml_scalar))
    }

    fn set_list(&mut self, id: &str, field: &str, items: &[String]) -> Result<(), EditError> {
        let value = (!items.is_empty()).then(|| format!("[{}]", items.join(", ")));
        self.replace_field(id, field, value)
    }

    /// Drop `item` from a list when present; `false` when the segment is
    /// absent or does not hold it.
    fn remove_from_list(&mut self, id: &str, field: &str, item: &str) -> Result<bool, EditError> {
        if !self.has_segment(id) {
            return Ok(false);
        }
        let items = self.list(id, field)?;
        if !items.iter().any(|i| i == item) {
            return Ok(false);
        }
        let rest: Vec<String> = items.into_iter().filter(|i| i != item).collect();
        self.set_list(id, field, &rest)?;
        Ok(true)
    }

    /// Append a segment as the last entry of `arrows:`, turning an empty
    /// `arrows: {}` into a block mapping first. `build` receives the segment
    /// and field indents of the file (2 and 4 when it has no segments yet) and
    /// returns the block's text.
    fn insert_segment(
        &mut self,
        build: impl FnOnce(usize, usize) -> String,
    ) -> Result<(), EditError> {
        let (header, _) = self.arrows_bounds()?;
        if self.arrows_is_empty_mapping(header) {
            "arrows:".clone_into(&mut self.lines[header]);
        }
        let (header, end) = self.arrows_bounds()?;
        let (sindent, findent) = match self.segment_indent(header, end) {
            Some(si) => {
                let first = (header + 1..end)
                    .find(|&i| !is_blank(&self.lines[i]) && !is_comment(&self.lines[i]))
                    .unwrap_or(header + 1);
                let fi = self.lines[first + 1..end]
                    .iter()
                    .find(|l| !is_blank(l) && !is_comment(l))
                    .map(|l| indent_of(l))
                    .filter(|&i| i > si)
                    .unwrap_or(si + 2);
                (si, fi)
            }
            None => (2, 4),
        };
        let at = (header + 1..end)
            .rev()
            .find(|&i| !is_blank(&self.lines[i]) && !is_comment(&self.lines[i]))
            .map_or(header + 1, |i| i + 1);
        let block = build(sindent, findent);
        for (k, line) in block.split('\n').enumerate() {
            self.lines.insert(at + k, line.to_owned());
        }
        Ok(())
    }
}

fn strip_comment(s: &str) -> &str {
    s.find(" #").map_or(s, |i| s[..i].trim_end())
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    for q in ['"', '\''] {
        if let Some(inner) = s.strip_prefix(q).and_then(|r| r.strip_suffix(q)) {
            return inner.to_owned();
        }
    }
    s.to_owned()
}

/// Items of an inline (`[a, b]`) or block (`- a`) list.
fn parse_list(text: &str) -> Vec<String> {
    let t = text.trim();
    if let Some(rest) = t.strip_prefix('[') {
        let inner = rest.split(']').next().unwrap_or("");
        return inner
            .split([',', '\n'])
            .map(unquote)
            .filter(|i| !i.is_empty())
            .collect();
    }
    t.lines()
        .filter_map(|l| l.trim().strip_prefix('-'))
        .map(|i| unquote(strip_comment(i.trim())))
        .filter(|i| !i.is_empty())
        .collect()
}

// ── pure text helpers ────────────────────────────────────────────────────────

/// Build a two-space-indented YAML block for a new segment (no trailing newline).
#[must_use]
#[cfg(test)]
fn build_segment_block(
    seg_id: &str,
    status: &str,
    detail: &str,
    blocks: &[SegmentId],
    children: &[SegmentId],
    parent: Option<&str>,
) -> String {
    build_segment_block_indented(seg_id, status, detail, blocks, children, parent, (2, 4))
}

/// Build a YAML block for a new segment (no trailing newline) with the
/// segment and field indents to use.
fn build_segment_block_indented(
    seg_id: &str,
    status: &str,
    detail: &str,
    blocks: &[SegmentId],
    children: &[SegmentId],
    parent: Option<&str>,
    (seg_indent, field_indent): (usize, usize),
) -> String {
    let (si, fi) = (" ".repeat(seg_indent), " ".repeat(field_indent));
    let mut lines = vec![format!("{si}{seg_id}:")];
    lines.push(format!("{fi}status: {status}"));
    lines.push(format!("{fi}detail: {}", yaml_scalar(detail)));
    if !blocks.is_empty() {
        lines.push(format!("{fi}blocks: [{}]", join_ids(blocks)));
    }
    if !children.is_empty() {
        lines.push(format!("{fi}children: [{}]", join_ids(children)));
    }
    if let Some(p) = parent {
        lines.push(format!("{fi}parent: {p}"));
    }
    lines.join("\n")
}

fn join_ids(ids: &[SegmentId]) -> String {
    ids.iter()
        .map(SegmentId::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Append `block` to the `arrows:` section of `content`, after its last
/// entry. `arrows: {}` becomes a block mapping first.
///
/// # Errors
/// [`EditError::InvalidIndex`] when there is no top-level `arrows:` key.
#[cfg(test)]
fn insert_into_arrows(content: &str, block: &str) -> Result<String, EditError> {
    let mut text = Text::parse(content);
    text.insert_segment(|_, _| block.to_owned())?;
    Ok(text.render())
}

/// Patch a scalar field on an existing segment in raw `index.yaml` text.
/// `value = Some(v)` adds or replaces the field (including a multi-line
/// value); `value = None` removes it. Everything else is untouched.
///
/// # Errors
/// [`EditError::SegmentNotFound`] when `seg_id` has no header under
/// `arrows:`, or [`EditError::InvalidIndex`] without an `arrows:` key.
#[cfg(test)]
fn patch_segment_scalar(
    content: &str,
    seg_id: &str,
    field: &str,
    value: Option<&str>,
) -> Result<String, EditError> {
    let mut text = Text::parse(content);
    text.set_scalar(seg_id, field, value)?;
    Ok(text.render())
}

/// Patch a list field on an existing segment in raw `index.yaml` text. An empty
/// `items` slice removes the field (block-form items included); otherwise the
/// whole field is replaced by `    {field}: [a, b]`.
///
/// # Errors
/// As [`patch_segment_scalar`].
#[cfg(test)]
fn patch_segment_inline_array(
    content: &str,
    seg_id: &str,
    field: &str,
    items: &[&str],
) -> Result<String, EditError> {
    let mut text = Text::parse(content);
    let items: Vec<String> = items.iter().map(|i| (*i).to_owned()).collect();
    text.set_list(seg_id, field, &items)?;
    Ok(text.render())
}

/// The items of a list field of a segment, read from raw `index.yaml` text in
/// inline or block form. Empty when the field is absent.
///
/// # Errors
/// As [`patch_segment_scalar`].
#[cfg(test)]
fn list_field(content: &str, seg_id: &str, field: &str) -> Result<Vec<String>, EditError> {
    Text::parse(content).list(seg_id, field)
}

/// Control characters and the Unicode line separators YAML treats as breaks.
fn is_special_char(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

/// Serialize a scalar value for inline YAML. Double-quotes anything a plain
/// scalar could misread: indicators, surrounding space, control characters, or
/// words YAML would turn into a bool, null or number.
#[must_use]
fn yaml_scalar(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let needs_quotes = s.is_empty()
        || s.contains([
            ':', '#', '[', ']', '{', '}', '|', '>', '&', '*', '!', ',', '\'', '"',
        ])
        || s.contains(is_special_char)
        || s.starts_with(['-', '?', '%', '@', '`', ' '])
        || s.ends_with(' ')
        || matches!(
            lower.as_str(),
            "true" | "false" | "yes" | "no" | "on" | "off" | "null" | "~" | "y" | "n"
        )
        || s.parse::<f64>().is_ok();
    if !needs_quotes {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if is_special_char(c) => {
                use std::fmt::Write as _;
                // Writing to a String cannot fail.
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::test_support::fixture_repo;
    use std::path::Path;

    fn seg(s: &str) -> SegmentId {
        SegmentId::parse(s).unwrap()
    }

    fn spec(s: &str) -> SpecId {
        SpecId::parse(s).unwrap()
    }

    fn read_index(repo: &LidRepo) -> String {
        std::fs::read_to_string(repo.root.join("docs/arrows/index.yaml")).unwrap()
    }

    fn reload(repo: &LidRepo) -> LidRepo {
        LidRepo::discover(&repo.root).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn ensure_within_refuses_a_dangling_symlink_leaf() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let link = root.path().join("overview.md");
        std::os::unix::fs::symlink(outside.path().join("planted.md"), &link).unwrap();
        let err = ensure_within(root.path(), &link).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(ensure_within(root.path(), &root.path().join("new/file.md")).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn ensure_within_refuses_a_dangling_symlink_ancestor() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path().join("missing"), root.path().join("docs"))
            .unwrap();
        let target = root.path().join("docs/intent/x/y.md");
        let err = ensure_within(root.path(), &target).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
    }

    #[cfg(unix)]
    #[test]
    fn ensure_within_refuses_a_link_to_a_hidden_file() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(".env"), "x").unwrap();
        let link = root.path().join("design.md");
        std::os::unix::fs::symlink(".env", &link).unwrap();
        let err = ensure_within(root.path(), &link).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
    }

    #[cfg(unix)]
    #[test]
    fn ensure_within_refuses_a_new_file_under_a_link_to_a_hidden_dir() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".hidden-dir")).unwrap();
        std::os::unix::fs::symlink(".hidden-dir", root.path().join("docs")).unwrap();
        let err = ensure_within(root.path(), &root.path().join("docs/new.md")).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
    }

    fn update(id: &str) -> UpdateSegment {
        UpdateSegment {
            segment_id: seg(id),
            status: None,
            next: None,
            drift: None,
            blocks: None,
            children: None,
            parent: None,
        }
    }

    fn add(id: &str) -> AddSegment {
        AddSegment {
            segment_id: seg(id),
            status: Status::Unmapped,
            detail: format!("{id}.md"),
            blocks: vec![],
            children: vec![],
            spec_prefix: None,
            parent: None,
        }
    }

    // ── update_segment ──────────────────────────────────────────────────────

    #[test]
    fn update_segment_status_changes_only_that_line_and_keeps_comment() {
        let (_dir, repo) = fixture_repo();
        let before = read_index(&repo);
        assert!(before.contains("# keep me"));

        let mut input = update("auth");
        input.status = Some(Status::Audited);
        update_segment(&repo, &input).unwrap();

        let after = read_index(&repo);
        assert_eq!(
            after,
            before.replace("status: MAPPED", "status: AUDITED"),
            "only the status line may change"
        );
        assert_eq!(
            reload(&repo).index.arrows[&seg("auth")].status,
            Status::Audited
        );
    }

    #[test]
    fn update_segment_quotes_next_with_colon_and_empty_next_removes_line() {
        let (_dir, repo) = fixture_repo();

        let mut input = update("auth");
        input.next = Some("fix: the thing".to_owned());
        update_segment(&repo, &input).unwrap();
        assert!(read_index(&repo).contains("    next: \"fix: the thing\""));
        assert_eq!(
            reload(&repo).index.arrows[&seg("auth")].next.as_deref(),
            Some("fix: the thing")
        );

        let repo = reload(&repo);
        let mut input = update("auth");
        input.next = Some(String::new());
        update_segment(&repo, &input).unwrap();
        assert!(!read_index(&repo).contains("next:"));
        assert_eq!(reload(&repo).index.arrows[&seg("auth")].next, None);
    }

    #[test]
    fn update_segment_unknown_segment_is_not_found() {
        let (_dir, repo) = fixture_repo();
        let err = update_segment(&repo, &update("ghost")).unwrap_err();
        assert!(matches!(err, EditError::SegmentNotFound(s) if s == "ghost"));
    }

    // ── remove_connection ───────────────────────────────────────────────────

    #[test]
    fn remove_blocks_connection_clears_both_sides() {
        let (_dir, repo) = fixture_repo();
        remove_connection(&repo, ConnectionKind::Blocks, &seg("auth"), &seg("billing")).unwrap();

        let after = reload(&repo);
        assert_eq!(after.index.arrows[&seg("auth")].blocks, []);
        assert_eq!(after.index.arrows[&seg("billing")].blocked_by, []);
        assert!(read_index(&repo).contains("# keep me"));
    }

    #[test]
    fn remove_blocked_by_connection_clears_both_sides() {
        let (_dir, repo) = fixture_repo();
        remove_connection(
            &repo,
            ConnectionKind::BlockedBy,
            &seg("billing"),
            &seg("auth"),
        )
        .unwrap();

        let after = reload(&repo);
        assert_eq!(after.index.arrows[&seg("auth")].blocks, []);
        assert_eq!(after.index.arrows[&seg("billing")].blocked_by, []);
    }

    #[test]
    fn remove_children_and_parent_connections_update_both_sides() {
        let (_dir, repo) = fixture_repo();
        let mut input = add("platform");
        input.children = vec![seg("auth"), seg("billing")];
        add_segment(&repo, &input).unwrap();

        let repo = reload(&repo);
        assert_eq!(
            repo.index.arrows[&seg("auth")].parent,
            Some(seg("platform"))
        );

        remove_connection(
            &repo,
            ConnectionKind::Children,
            &seg("platform"),
            &seg("auth"),
        )
        .unwrap();
        let repo = reload(&repo);
        assert_eq!(repo.index.arrows[&seg("auth")].parent, None);
        assert_eq!(
            repo.index.arrows[&seg("platform")].children,
            vec![seg("billing")]
        );

        remove_connection(
            &repo,
            ConnectionKind::Parent,
            &seg("billing"),
            &seg("platform"),
        )
        .unwrap();
        let repo = reload(&repo);
        assert_eq!(repo.index.arrows[&seg("billing")].parent, None);
        assert_eq!(repo.index.arrows[&seg("platform")].children, []);
    }

    #[test]
    fn remove_connection_unknown_segment_is_not_found() {
        let (_dir, repo) = fixture_repo();
        let err = remove_connection(&repo, ConnectionKind::Blocks, &seg("ghost"), &seg("auth"))
            .unwrap_err();
        assert!(matches!(err, EditError::SegmentNotFound(_)));
    }

    // ── add_segment ─────────────────────────────────────────────────────────

    #[test]
    fn add_segment_inserts_before_next_top_level_key() {
        let (_dir, repo) = fixture_repo();
        let index = repo.root.join("docs/arrows/index.yaml");
        let mut raw = std::fs::read_to_string(&index).unwrap();
        raw.push_str("unmapped:\n  docs: {}\n");
        std::fs::write(&index, raw).unwrap();

        let mut input = add("payments");
        input.blocks = vec![seg("billing")];
        let msg = add_segment(&repo, &input).unwrap();
        assert_eq!(msg, "added segment payments (prefix: PAYMENTS)");

        let after = read_index(&repo);
        assert!(after.contains("\n  payments:\n"), "{after}");
        let at = after.find("  payments:").unwrap();
        assert!(at < after.find("unmapped:").unwrap());
        assert!(after.contains("    blocks: [billing]"));
        assert!(reload(&repo).index.arrows.contains_key(&seg("payments")));
    }

    #[test]
    fn add_segment_with_children_backfills_parent_and_keeps_comment() {
        let (_dir, repo) = fixture_repo();
        let before = read_index(&repo);

        let mut input = add("platform");
        input.children = vec![seg("auth")];
        add_segment(&repo, &input).unwrap();

        let after = read_index(&repo);
        assert!(after.contains("# keep me"));
        assert!(after.contains("    blocks: [billing]\n    blockedBy: []"));
        let loaded = reload(&repo);
        assert_eq!(
            loaded.index.arrows[&seg("auth")].parent,
            Some(seg("platform"))
        );
        // Everything that was there is still there, in order.
        for line in before.lines() {
            assert!(after.contains(line), "lost line {line:?}");
        }
    }

    #[test]
    fn add_segment_does_not_overwrite_existing_intent_files() {
        let (_dir, repo) = fixture_repo();
        let intent = repo.root.join("docs/intent/payments");
        std::fs::create_dir_all(&intent).unwrap();
        std::fs::write(intent.join("payments-specs.md"), "mine\n").unwrap();

        add_segment(&repo, &add("payments")).unwrap();

        assert_eq!(
            std::fs::read_to_string(intent.join("payments-specs.md")).unwrap(),
            "mine\n"
        );
        assert!(intent.join("payments-design.md").exists());
        assert!(repo.root.join("docs/arrows/payments.md").exists());
    }

    #[test]
    fn add_segment_duplicate_is_rejected() {
        let (_dir, repo) = fixture_repo();
        let before = read_index(&repo);
        let err = add_segment(&repo, &add("auth")).unwrap_err();
        assert!(matches!(err, EditError::DuplicateSegment(s) if s == "auth"));
        assert_eq!(read_index(&repo), before);
    }

    #[test]
    fn add_segment_nested_uses_parent_in_prefix_and_path() {
        let (_dir, repo) = fixture_repo();
        let mut input = add("login");
        input.parent = Some(seg("auth"));
        let msg = add_segment(&repo, &input).unwrap();
        assert_eq!(msg, "added segment login (prefix: AUTH-LOGIN)");
        assert!(
            repo.root
                .join("docs/intent/auth/login/login-specs.md")
                .exists()
        );
    }

    // ── add_spec ────────────────────────────────────────────────────────────

    /// Put `next: <next>` into the auth specs file's frontmatter (creating the
    /// block when there is none), optionally behind a BOM and with CRLF ends.
    fn with_next(repo: &LidRepo, next: &str, bom: bool, crlf: bool) -> PathBuf {
        let path = repo.root.join("docs/intent/auth/auth-specs.md");
        let body = std::fs::read_to_string(&path).unwrap();
        let body = body.strip_prefix("---\n").map_or_else(
            || format!("---\nnext: {next}\n---\n{body}"),
            |rest| format!("---\nnext: {next}\n{rest}"),
        );
        let body = if crlf {
            body.replace('\n', "\r\n")
        } else {
            body
        };
        let body = if bom { format!("\u{feff}{body}") } else { body };
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn add_spec_bumps_next_in_bom_prefixed_file() {
        let (_dir, repo) = fixture_repo();
        let path = with_next(&repo, "40", true, false);
        add_spec(&reload(&repo), &seg("auth"), &spec("AUTH-040"), "Forty.").unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.starts_with('\u{feff}'), "{after}");
        assert!(after.contains("\nnext: 41\n"), "{after}");
    }

    #[test]
    fn add_spec_bumps_next_keeping_crlf() {
        let (_dir, repo) = fixture_repo();
        let path = with_next(&repo, "40", false, true);
        add_spec(&reload(&repo), &seg("auth"), &spec("AUTH-040"), "Forty.").unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.contains("\r\nnext: 41\r\n"), "{after}");
    }

    #[test]
    fn add_spec_refuses_malformed_next_and_writes_nothing() {
        let (_dir, repo) = fixture_repo();
        let path = with_next(&repo, "43 # keep", false, false);
        let before = std::fs::read_to_string(&path).unwrap();
        let err = add_spec(&reload(&repo), &seg("auth"), &spec("AUTH-005"), "Five.").unwrap_err();
        assert!(
            matches!(&err, EditError::InvalidNext(v) if v == "43 # keep"),
            "{err:?}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn add_spec_below_next_leaves_mark() {
        let (_dir, repo) = fixture_repo();
        let path = with_next(&repo, "40", false, false);
        add_spec(&reload(&repo), &seg("auth"), &spec("AUTH-010"), "Ten.").unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.contains("\nnext: 40\n"), "{after}");
    }

    #[test]
    fn add_spec_without_next_adds_no_key() {
        let (_dir, repo) = fixture_repo();
        let path = repo.root.join("docs/intent/auth/auth-specs.md");
        let before = std::fs::read_to_string(&path).unwrap();
        add_spec(&repo, &seg("auth"), &spec("AUTH-005"), "Five.").unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(!after.contains("next:"), "{after}");
        assert!(after.starts_with(&before), "{after}");
    }

    #[test]
    fn add_spec_appends_open_line_to_segment_spec_file() {
        let (_dir, repo) = fixture_repo();
        add_spec(
            &repo,
            &seg("auth"),
            &spec("AUTH-005"),
            "The system shall log out.",
        )
        .unwrap();

        let loaded = reload(&repo);
        let file = loaded.segment_spec_file("auth").unwrap();
        let line = file
            .specs
            .iter()
            .find(|s| s.id == spec("AUTH-005"))
            .unwrap();
        assert_eq!(line.status, SpecStatus::Open);
        assert_eq!(line.text, "The system shall log out.");
    }

    #[test]
    fn add_spec_duplicate_id_is_rejected() {
        let (_dir, repo) = fixture_repo();
        let err = add_spec(&repo, &seg("auth"), &spec("AUTH-001"), "x").unwrap_err();
        assert!(matches!(err, EditError::DuplicateSpec(s) if s == "AUTH-001"));
    }

    #[test]
    fn add_spec_wrong_declared_prefix_is_rejected_and_writes_nothing() {
        let (_dir, repo) = fixture_repo();
        let path = repo.root.join("docs/intent/auth/auth-specs.md");
        let before = std::fs::read_to_string(&path).unwrap();
        let err = add_spec(&repo, &seg("auth"), &spec("BILLING-009"), "x").unwrap_err();
        assert!(
            matches!(&err, EditError::PrefixMismatch { id, prefix } if id == "BILLING-009" && prefix == "AUTH"),
            "{err:?}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }

    // @spec CORE-038
    #[test]
    fn add_spec_requires_the_effective_prefix_of_an_empty_undeclared_file() {
        let (_dir, repo) = fixture_repo();
        let path = repo.root.join("docs/intent/auth/auth-specs.md");
        std::fs::write(&path, "# auth specs\n").unwrap();
        let repo = reload(&repo);
        let err = add_spec(&repo, &seg("auth"), &spec("QUUX-001"), "x").unwrap_err();
        assert!(
            matches!(&err, EditError::PrefixMismatch { id, prefix } if id == "QUUX-001" && prefix == "AUTH"),
            "{err:?}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# auth specs\n");
        // What lid_next_spec_id offers is what lid_add_spec accepts.
        let file = repo.segment_spec_file("auth").unwrap();
        let next = repo.next_spec_id(file).unwrap();
        add_spec(&repo, &seg("auth"), &next, "x").unwrap();
    }

    // @spec CORE-038
    #[test]
    fn add_spec_honours_a_design_doc_prefix() {
        let (_dir, repo) = fixture_repo();
        let path = repo.root.join("docs/intent/auth/auth-specs.md");
        std::fs::write(&path, "# auth specs\n").unwrap();
        let design = repo.root.join("docs/intent/auth/auth-design.md");
        let text = std::fs::read_to_string(&design).unwrap();
        std::fs::write(&design, format!("---\nprefix: LOGIN\n---\n{text}")).unwrap();
        let repo = reload(&repo);
        let err = add_spec(&repo, &seg("auth"), &spec("AUTH-001"), "x").unwrap_err();
        assert!(
            matches!(&err, EditError::PrefixMismatch { prefix, .. } if prefix == "LOGIN"),
            "{err:?}"
        );
        add_spec(&repo, &seg("auth"), &spec("LOGIN-001"), "x").unwrap();
    }

    // @spec CORE-037
    #[test]
    fn add_spec_below_next_is_added_with_a_warning() {
        let (_dir, repo) = fixture_repo();
        let path = repo.root.join("docs/intent/auth/auth-specs.md");
        let text = std::fs::read_to_string(&path).unwrap();
        let text = match text.strip_prefix("---\n") {
            Some(rest) => format!("---\nnext: 40\n{rest}"),
            None => format!("---\nnext: 40\n---\n{text}"),
        };
        std::fs::write(&path, &text).unwrap();
        let repo = reload(&repo);

        let added = add_spec_in(&repo, &seg("auth"), &spec("AUTH-010"), "Gap.", None).unwrap();
        let warning = added.warning.unwrap();
        assert!(
            warning.contains("AUTH-010 is below the file's `next: 40`"),
            "{warning}"
        );
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.contains("- [ ] **AUTH-010**: Gap."));
        assert!(after.contains("next: 40\n"), "the mark stays: {after}");
        let msg = add_spec(&repo, &seg("auth"), &spec("AUTH-011"), "Gap.").unwrap();
        assert!(msg.contains("(warning: AUTH-011 is below"), "{msg}");

        let at = add_spec_in(&repo, &seg("auth"), &spec("AUTH-040"), "Next.", None).unwrap();
        assert_eq!(at.warning, None);
    }

    #[test]
    fn add_spec_creates_missing_file_with_prefix_frontmatter() {
        let (_dir, repo) = fixture_repo();
        add_segment(&repo, &add("payments")).unwrap();
        let specs = repo.root.join("docs/intent/payments/payments-specs.md");
        std::fs::remove_file(&specs).unwrap();
        let repo = reload(&repo);

        add_spec(&repo, &seg("payments"), &spec("PAY-001"), "Charge.").unwrap();

        let content = std::fs::read_to_string(&specs).unwrap();
        assert!(content.starts_with("---\nprefix: PAY\n---\n"), "{content}");
        assert!(content.contains("- [ ] **PAY-001**: Charge."));
    }

    #[test]
    fn add_spec_id_owned_by_longer_prefix_names_owner() {
        let (_dir, repo) = fixture_repo();
        let mut input = add("ui");
        input.parent = Some(seg("auth"));
        add_segment(&repo, &input).unwrap();
        let repo = reload(&repo);
        let path = repo.root.join("docs/intent/auth/auth-specs.md");
        let before = std::fs::read_to_string(&path).unwrap();

        let err = add_spec(&repo, &seg("auth"), &spec("AUTH-UI-001"), "x").unwrap_err();

        assert!(
            matches!(&err, EditError::OwnedByOtherFile { id, prefix, path }
                if id == "AUTH-UI-001" && prefix == "AUTH-UI" && path.ends_with("ui-specs.md")),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            "spec ID AUTH-UI-001 belongs to docs/intent/auth/ui/ui-specs.md (prefix AUTH-UI)"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn add_spec_undeclared_file_takes_prefix_from_its_ids() {
        let (_dir, repo) = fixture_repo();
        add_segment(&repo, &add("task")).unwrap();
        let path = repo.root.join("docs/intent/task/task-specs.md");
        let body = "# task specs\n\n- [ ] **TASK-001**: x.\n";
        std::fs::write(&path, body).unwrap();
        let repo = reload(&repo);

        let err = add_spec(&repo, &seg("task"), &spec("ZED-009"), "y").unwrap_err();

        assert!(
            matches!(&err, EditError::PrefixMismatch { id, prefix } if id == "ZED-009" && prefix == "TASK"),
            "{err:?}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
    }

    #[test]
    fn add_spec_unknown_section_is_rejected_and_writes_nothing() {
        let (_dir, repo) = fixture_repo();
        let path = repo.root.join("docs/intent/auth/auth-specs.md");
        let before = std::fs::read_to_string(&path).unwrap();
        let err =
            add_spec_in(&repo, &seg("auth"), &spec("AUTH-005"), "x", Some("Nope")).unwrap_err();
        assert!(
            matches!(&err, EditError::SectionNotFound(s) if s == "Nope"),
            "{err:?}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn add_spec_keeps_the_backtick_form_of_the_file() {
        let (_dir, repo) = fixture_repo();
        let path = repo.root.join("docs/intent/auth/auth-specs.md");
        let body =
            "# s\n\n## Auth\n\n- `[x]` **AUTH-001**: a.\n- `[ ]` **AUTH-002**: b.\n\n## Other\n";
        std::fs::write(&path, body).unwrap();
        add_spec_in(
            &reload(&repo),
            &seg("auth"),
            &spec("AUTH-003"),
            "c.",
            Some("Auth"),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# s\n\n## Auth\n\n- `[x]` **AUTH-001**: a.\n- `[ ]` **AUTH-002**: b.\n- `[ ]` **AUTH-003**: c.\n\n## Other\n"
        );
        add_spec(&reload(&repo), &seg("auth"), &spec("AUTH-004"), "d.").unwrap();
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .ends_with("## Other\n- `[ ]` **AUTH-004**: d.\n")
        );
    }

    #[test]
    fn add_spec_section_on_missing_file_is_rejected_and_creates_nothing() {
        let (_dir, repo) = fixture_repo();
        add_segment(&repo, &add("payments")).unwrap();
        let specs = repo.root.join("docs/intent/payments/payments-specs.md");
        std::fs::remove_file(&specs).unwrap();
        let repo = reload(&repo);
        let err =
            add_spec_in(&repo, &seg("payments"), &spec("PAY-001"), "x", Some("Main")).unwrap_err();
        assert!(
            matches!(&err, EditError::SectionNotFound(s) if s == "Main"),
            "{err:?}"
        );
        assert!(!specs.exists());
    }

    // ── insert_in_section ───────────────────────────────────────────────────

    const NEW: &str = "- [ ] **A-9**: new.\n";

    #[test]
    fn insert_in_section_goes_after_last_spec_of_a_middle_section() {
        let text = "# s\n\n## A\n\n- [x] **A-1**: a.\n- [ ] **A-2**: b.\n\nprose\n\n## B\n\n- [ ] **A-3**: c.\n";
        assert_eq!(
            insert_in_section(text, "A", NEW).unwrap(),
            "# s\n\n## A\n\n- [x] **A-1**: a.\n- [ ] **A-2**: b.\n- [ ] **A-9**: new.\n\nprose\n\n## B\n\n- [ ] **A-3**: c.\n"
        );
    }

    #[test]
    fn insert_in_section_without_specs_goes_after_heading() {
        let text = "# s\n\n## A\n\nprose\n\n## B\n";
        assert_eq!(
            insert_in_section(text, "A", NEW).unwrap(),
            "# s\n\n## A\n\n- [ ] **A-9**: new.\n\nprose\n\n## B\n"
        );
    }

    #[test]
    fn insert_in_section_includes_subsections_and_a_subsection_ends_at_next_peer() {
        let text = "## A\n\n- [ ] **A-1**: a.\n\n### Sub\n\n- [ ] **A-2**: b.\n\n## B\n\n- [ ] **A-3**: c.\n";
        assert_eq!(
            insert_in_section(text, "A", NEW).unwrap(),
            "## A\n\n- [ ] **A-1**: a.\n\n### Sub\n\n- [ ] **A-2**: b.\n- [ ] **A-9**: new.\n\n## B\n\n- [ ] **A-3**: c.\n"
        );
        assert_eq!(
            insert_in_section(text, "Sub", NEW).unwrap(),
            "## A\n\n- [ ] **A-1**: a.\n\n### Sub\n\n- [ ] **A-2**: b.\n- [ ] **A-9**: new.\n\n## B\n\n- [ ] **A-3**: c.\n"
        );
    }

    #[test]
    fn insert_in_last_section_runs_to_end_of_file() {
        let text = "## A\n\n- [ ] **A-1**: a.\n\n## B\n\n- [ ] **A-2**: b.\n\ntrailing prose\n";
        assert_eq!(
            insert_in_section(text, "B", NEW).unwrap(),
            "## A\n\n- [ ] **A-1**: a.\n\n## B\n\n- [ ] **A-2**: b.\n- [ ] **A-9**: new.\n\ntrailing prose\n"
        );
    }

    #[test]
    fn insert_in_unknown_section_is_none() {
        assert_eq!(
            insert_in_section("## A\n\n- [ ] **A-1**: a.\n", "B", NEW),
            None
        );
    }

    #[test]
    fn insert_in_section_after_backtick_specs() {
        let text = "## Sessions\n\n- `[x]` **A-1**: a.\n\n## Other\n";
        assert_eq!(
            insert_in_section(text, "Sessions", NEW).unwrap(),
            "## Sessions\n\n- `[x]` **A-1**: a.\n- [ ] **A-9**: new.\n\n## Other\n"
        );
    }

    #[test]
    fn insert_in_section_skips_headings_and_specs_in_fences() {
        // A heading inside a fence is not the section.
        let text = "# s\n\n```md\n## Sessions\n```\n\n## Sessions\n\n- [ ] **A-1**: a.\n";
        assert_eq!(
            insert_in_section(text, "Sessions", NEW).unwrap(),
            "# s\n\n```md\n## Sessions\n```\n\n## Sessions\n\n- [ ] **A-1**: a.\n- [ ] **A-9**: new.\n"
        );
        // A fenced heading does not end the section, and a fenced spec is not
        // the last spec.
        let text = "## A\n\n- [ ] **A-1**: a.\n\n```\n# not a heading\n- [ ] **A-8**: example\n```\n\n- [ ] **A-2**: b.\n";
        assert_eq!(
            insert_in_section(text, "A", NEW).unwrap(),
            "## A\n\n- [ ] **A-1**: a.\n\n```\n# not a heading\n- [ ] **A-8**: example\n```\n\n- [ ] **A-2**: b.\n- [ ] **A-9**: new.\n"
        );
        let text = "## A\n\n- [ ] **A-1**: a.\n\n<!--\n- [ ] **A-8**: old\n-->\n";
        assert_eq!(
            insert_in_section(text, "A", NEW).unwrap(),
            "## A\n\n- [ ] **A-1**: a.\n- [ ] **A-9**: new.\n\n<!--\n- [ ] **A-8**: old\n-->\n"
        );
    }

    // ── set_spec_status ─────────────────────────────────────────────────────

    #[test]
    fn set_spec_status_rewrites_marker_by_id() {
        let (_dir, repo) = fixture_repo();
        let path = repo.root.join("docs/intent/auth/auth-specs.md");
        let before = std::fs::read_to_string(&path).unwrap();

        let msg = set_spec_status(&repo, &spec("AUTH-002"), SpecStatus::Implemented).unwrap();
        assert_eq!(msg, "updated AUTH-002 to implemented");

        let after = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            after,
            before.replace("- [ ] **AUTH-002**", "- [x] **AUTH-002**")
        );
    }

    /// Swap the specs file for a link to `hidden_rel` after discovery, so the
    /// edit reaches `ensure_within` rather than being dropped by discovery.
    #[cfg(unix)]
    fn swap_specs_for_link(repo: &LidRepo, hidden_rel: &str) -> PathBuf {
        let path = repo.root.join("docs/intent/auth/auth-specs.md");
        let hidden = repo.root.join(hidden_rel);
        std::fs::create_dir_all(hidden.parent().unwrap()).unwrap();
        let body = std::fs::read_to_string(&path).unwrap() + "API_KEY=TOP-SECRET\n";
        std::fs::write(&hidden, body).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(format!("../../../{hidden_rel}"), &path).unwrap();
        path
    }

    #[cfg(unix)]
    fn assert_refused_and_link_kept(err: &EditError, path: &Path) {
        assert!(
            matches!(err, EditError::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied),
            "{err:?}"
        );
        assert!(
            std::fs::symlink_metadata(path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[cfg(unix)]
    #[test]
    fn set_spec_status_through_a_link_to_a_hidden_file_is_refused() {
        let (_dir, repo) = fixture_repo();
        let path = swap_specs_for_link(&repo, ".secret");
        let err = set_spec_status(&repo, &spec("AUTH-002"), SpecStatus::Implemented).unwrap_err();
        assert_refused_and_link_kept(&err, &path);
    }

    #[cfg(unix)]
    #[test]
    fn set_spec_status_through_a_link_into_a_hidden_dir_is_refused() {
        let (_dir, repo) = fixture_repo();
        let path = swap_specs_for_link(&repo, ".hidden/specs.md");
        let err = set_spec_status(&repo, &spec("AUTH-002"), SpecStatus::Implemented).unwrap_err();
        assert_refused_and_link_kept(&err, &path);
    }

    #[test]
    fn set_spec_status_unknown_id_is_not_found() {
        let (_dir, repo) = fixture_repo();
        let err = set_spec_status(&repo, &spec("AUTH-999"), SpecStatus::Open).unwrap_err();
        assert!(matches!(err, EditError::SpecNotFound(s) if s == "AUTH-999"));
    }

    // ── review fixes ────────────────────────────────────────────────────────

    fn write_index(repo: &LidRepo, content: &str) -> LidRepo {
        std::fs::write(repo.root.join("docs/arrows/index.yaml"), content).unwrap();
        reload(repo)
    }

    const BLOCK_FORM: &str = "schema_version: 2
arrows:
  auth:
    status: MAPPED
    detail: auth.md
    blocks:
      - billing
      - pay
  billing:
    status: PARTIAL
    detail: billing.md
    blockedBy:
      - auth
  pay:
    status: OK
    detail: pay.md
";

    #[test]
    fn block_form_lists_are_replaced_whole() {
        let (_dir, repo) = fixture_repo();
        let repo = write_index(&repo, BLOCK_FORM);

        remove_connection(&repo, ConnectionKind::Blocks, &seg("auth"), &seg("billing")).unwrap();

        let after = reload(&repo);
        assert_eq!(after.index.arrows[&seg("auth")].blocks, vec![seg("pay")]);
        assert_eq!(after.index.arrows[&seg("billing")].blocked_by, []);
        assert!(!read_index(&repo).contains("      - billing"));
    }

    #[test]
    fn block_form_list_emptied_leaves_no_dangling_items() {
        let (_dir, repo) = fixture_repo();
        let repo = write_index(&repo, BLOCK_FORM);
        let mut input = update("auth");
        input.blocks = Some(vec![]);
        update_segment(&repo, &input).unwrap();
        let after = reload(&repo);
        assert_eq!(after.index.arrows[&seg("auth")].blocks, []);
        assert_eq!(
            after.index.arrows[&seg("pay")].detail.to_str(),
            Some("pay.md")
        );
    }

    #[test]
    fn block_scalar_next_is_cleared_and_replaced_as_a_whole() {
        let (_dir, repo) = fixture_repo();
        let src = "schema_version: 2
arrows:
  auth:
    status: MAPPED
    detail: auth.md
    next: >-
      line one
      line two
    drift: kept
";
        let repo = write_index(&repo, src);

        let mut clear = update("auth");
        clear.next = Some(String::new());
        update_segment(&repo, &clear).unwrap();
        let a = reload(&repo).index.arrows[&seg("auth")].clone();
        assert_eq!((a.next, a.drift.as_deref()), (None, Some("kept")));

        let repo = write_index(&repo, src);
        let mut set = update("auth");
        set.next = Some("new".to_owned());
        update_segment(&repo, &set).unwrap();
        let a = reload(&repo).index.arrows[&seg("auth")].clone();
        assert_eq!(
            (a.next.as_deref(), a.drift.as_deref()),
            (Some("new"), Some("kept"))
        );
        assert!(!read_index(&repo).contains("line one"));
    }

    #[test]
    fn scalar_with_value_on_next_line_is_replaced_not_duplicated() {
        let (_dir, repo) = fixture_repo();
        let src = "schema_version: 2
arrows:
  auth:
    status: MAPPED
    detail: auth.md
    next:
      folded value
";
        let repo = write_index(&repo, src);
        let mut set = update("auth");
        set.next = Some("fresh".to_owned());
        update_segment(&repo, &set).unwrap();
        assert_eq!(read_index(&repo).matches("next:").count(), 1);
        assert_eq!(
            reload(&repo).index.arrows[&seg("auth")].next.as_deref(),
            Some("fresh")
        );
    }

    #[test]
    fn header_with_comment_and_taxonomy_namesake_is_matched_in_arrows_only() {
        let (_dir, repo) = fixture_repo();
        let src = "schema_version: 2
taxonomy:
  auth:
    - billing
arrows:
  auth:   # the auth segment
    status: MAPPED
    detail: auth.md
  billing:
    status: OK
    detail: billing.md
";
        let repo = write_index(&repo, src);
        let mut input = update("auth");
        input.status = Some(Status::Audited);
        update_segment(&repo, &input).unwrap();

        let after = reload(&repo);
        assert_eq!(after.index.arrows[&seg("auth")].status, Status::Audited);
        assert_eq!(after.index.taxonomy["auth"], vec![seg("billing")]);
    }

    #[test]
    fn crlf_files_stay_crlf() {
        let (_dir, repo) = fixture_repo();
        let crlf = read_index(&repo).replace('\n', "\r\n");
        let repo = write_index(&repo, &crlf);

        let mut input = update("auth");
        input.status = Some(Status::Audited);
        input.next = Some("go".to_owned());
        update_segment(&repo, &input).unwrap();

        let after = read_index(&repo);
        assert_eq!(
            after.matches('\n').count(),
            after.matches("\r\n").count(),
            "{after:?}"
        );
        assert!(after.contains("status: AUDITED\r\n"));
        assert_eq!(
            reload(&repo).index.arrows[&seg("auth")].status,
            Status::Audited
        );
    }

    #[test]
    fn missing_header_is_an_error_and_writes_nothing() {
        let (_dir, repo) = fixture_repo();
        let src = "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n";
        let trimmed = write_index(&repo, src);
        // `repo` still believes billing exists; the file no longer has it.
        let mut input = update("billing");
        input.status = Some(Status::Ok);
        let err = update_segment(&repo, &input).unwrap_err();
        assert!(
            matches!(&err, EditError::SegmentNotFound(s) if s == "billing"),
            "{err:?}"
        );
        assert_eq!(read_index(&trimmed), src);
    }

    #[test]
    fn detail_needing_quotes_round_trips() {
        let (_dir, repo) = fixture_repo();
        let mut input = add("odd");
        input.detail = "'odd.md".to_owned();
        add_segment(&repo, &input).unwrap();
        assert_eq!(
            reload(&repo).index.arrows[&seg("odd")].detail.to_str(),
            Some("'odd.md")
        );
    }

    #[test]
    fn yaml_scalar_quotes_leading_indicators_and_control_chars() {
        for v in [
            "'x", "\"x", "-x", "?x", "%x", "@x", "`x", " x", "x ", "a\tb", "true", "null", "12",
        ] {
            assert!(
                yaml_scalar(v).starts_with('"'),
                "{v:?} -> {}",
                yaml_scalar(v)
            );
        }
        assert_eq!(yaml_scalar("a\tb"), "\"a\\tb\"");
        assert_eq!(yaml_scalar("auth/overview.md"), "auth/overview.md");
    }

    #[test]
    fn add_segment_with_parent_appends_to_parent_children() {
        let (_dir, repo) = fixture_repo();
        let mut input = add("login");
        input.parent = Some(seg("auth"));
        add_segment(&repo, &input).unwrap();
        let after = reload(&repo);
        assert_eq!(
            after.index.arrows[&seg("auth")].children,
            vec![seg("login")]
        );
        assert_eq!(after.index.arrows[&seg("login")].parent, Some(seg("auth")));
    }

    #[test]
    fn add_segment_adopting_a_child_detaches_it_from_its_old_parent() {
        let (_dir, repo) = fixture_repo();
        let mut first = add("old");
        first.children = vec![seg("auth")];
        add_segment(&repo, &first).unwrap();

        let repo = reload(&repo);
        let mut second = add("new");
        second.children = vec![seg("auth")];
        add_segment(&repo, &second).unwrap();

        let after = reload(&repo);
        assert_eq!(after.index.arrows[&seg("old")].children, []);
        assert_eq!(after.index.arrows[&seg("auth")].parent, Some(seg("new")));
        assert_eq!(after.index.arrows[&seg("new")].children, vec![seg("auth")]);
    }

    #[test]
    fn add_segment_into_empty_flow_mapping_arrows() {
        let (_dir, repo) = fixture_repo();
        let repo = write_index(&repo, "schema_version: 2\narrows: {}\n");
        add_segment(&repo, &add("first")).unwrap();
        assert!(reload(&repo).index.arrows.contains_key(&seg("first")));
    }

    #[test]
    fn detail_escaping_the_repo_is_rejected() {
        let (dir, repo) = fixture_repo();
        let before = read_index(&repo);
        for bad in ["../../../x.md", "/tmp/abs-x.md", "../../..", ""] {
            let mut input = add("evil");
            input.detail = bad.to_owned();
            let err = add_segment(&repo, &input).unwrap_err();
            assert!(
                matches!(err, EditError::InvalidDetail(_)),
                "{bad:?}: {err:?}"
            );
        }
        assert_eq!(read_index(&repo), before);
        assert!(!dir.path().join("../x.md").exists());
    }

    #[test]
    fn detail_climbing_into_the_intent_tree_is_allowed() {
        let (_dir, repo) = fixture_repo();
        let mut input = add("deep");
        input.detail = "../intent/deep/deep-design.md".to_owned();
        add_segment(&repo, &input).unwrap();
        assert!(repo.root.join("docs/intent/deep/deep-design.md").exists());
    }

    #[test]
    fn remove_connection_reads_the_file_not_the_stale_snapshot() {
        let (_dir, repo) = fixture_repo();
        // Another tool adds pay to auth.blocks after the repo was loaded.
        let raw = read_index(&repo).replace("blocks: [billing]", "blocks: [billing, pay]");
        std::fs::write(repo.root.join("docs/arrows/index.yaml"), raw).unwrap();

        remove_connection(&repo, ConnectionKind::Blocks, &seg("auth"), &seg("billing")).unwrap();

        assert!(read_index(&repo).contains("blocks: [pay]"));
    }

    #[test]
    fn removing_a_connection_that_does_not_exist_is_an_error() {
        let (_dir, repo) = fixture_repo();
        let before = read_index(&repo);
        let err = remove_connection(&repo, ConnectionKind::Blocks, &seg("billing"), &seg("auth"))
            .unwrap_err();
        assert!(
            matches!(err, EditError::ConnectionNotFound { .. }),
            "{err:?}"
        );
        assert_eq!(read_index(&repo), before);
    }

    #[test]
    fn atomic_write_leaves_no_temp_files_and_uses_distinct_names() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("f.yaml");
        atomic_write(&target, "one").unwrap();
        atomic_write(&target, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "two");
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["f.yaml"]);
        assert_ne!(temp_path(&target), temp_path(&target));
    }

    #[test]
    fn add_segment_scaffold_failure_leaves_index_untouched() {
        let (_dir, repo) = fixture_repo();
        let before = read_index(&repo);
        // A file where the intent directory must go makes scaffolding fail.
        std::fs::write(repo.root.join("docs/intent/payments"), "in the way").unwrap();
        let err = add_segment(&repo, &add("payments")).unwrap_err();
        assert!(matches!(err, EditError::Io(_)), "{err:?}");
        assert_eq!(read_index(&repo), before);
    }

    #[test]
    fn add_spec_rejects_empty_or_multiline_text() {
        let (_dir, repo) = fixture_repo();
        let path = repo.root.join("docs/intent/auth/auth-specs.md");
        let before = std::fs::read_to_string(&path).unwrap();
        for bad in ["", "   ", "two\nlines", "cr\rhere"] {
            let err = add_spec(&repo, &seg("auth"), &spec("AUTH-009"), bad).unwrap_err();
            assert!(
                matches!(err, EditError::InvalidSpecText(_)),
                "{bad:?}: {err:?}"
            );
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn insert_into_arrows_without_arrows_key_is_an_error() {
        let err = insert_into_arrows("schema_version: 2\n", "  a:").unwrap_err();
        assert!(matches!(err, EditError::InvalidIndex(_)), "{err:?}");
    }

    #[test]
    fn list_field_reads_inline_and_block_forms() {
        assert_eq!(
            list_field(BLOCK_FORM, "auth", "blocks").unwrap(),
            ["billing", "pay"]
        );
        assert_eq!(
            list_field("arrows:\n  a:\n    blocks: [x, \"y\"]\n", "a", "blocks").unwrap(),
            ["x", "y"]
        );
        assert_eq!(
            list_field(BLOCK_FORM, "pay", "blocks").unwrap(),
            Vec::<String>::new()
        );
        assert!(matches!(
            list_field(BLOCK_FORM, "nope", "blocks"),
            Err(EditError::SegmentNotFound(_))
        ));
    }

    // ── second review round ─────────────────────────────────────────────────

    fn index_with(repo: &LidRepo, content: &str) -> (LidRepo, String) {
        (write_index(repo, content), content.to_owned())
    }

    fn only_one(haystack: &str, needle: &str) {
        assert_eq!(haystack.matches(needle).count(), 1, "{haystack}");
    }

    #[test]
    fn a_patch_that_does_not_reload_is_refused_and_writes_nothing() {
        let (_dir, repo) = fixture_repo();
        // A complex key is a shape the patcher does not recognise: it would
        // append a second `next` and produce an index that cannot load.
        let src = "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n    ? next\n    : old\n";
        let (repo, src) = index_with(&repo, src);
        let mut input = update("auth");
        input.next = Some("new".to_owned());
        let err = update_segment(&repo, &input).unwrap_err();
        assert!(matches!(err, EditError::InvalidIndex(_)), "{err:?}");
        assert_eq!(read_index(&repo), src);
    }

    #[test]
    fn column_zero_commented_out_field_inside_a_segment_does_not_end_it() {
        let (_dir, repo) = fixture_repo();
        let (repo, _) = index_with(
            &repo,
            "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n#    blocks: [billing]\n    detail: auth.md\n    next: old\n  billing:\n    status: OK\n    detail: billing.md\n",
        );
        let mut input = update("auth");
        input.next = Some("new".to_owned());
        update_segment(&repo, &input).unwrap();
        only_one(&read_index(&repo), "next:");
        assert_eq!(
            reload(&repo).index.arrows[&seg("auth")].next.as_deref(),
            Some("new")
        );
    }

    #[test]
    fn indented_comment_between_fields_does_not_end_the_segment() {
        let (_dir, repo) = fixture_repo();
        let (repo, _) = index_with(
            &repo,
            "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n  # note\n    detail: auth.md\n    next: old\n  billing:\n    status: OK\n    detail: billing.md\n",
        );
        let mut input = update("auth");
        input.next = Some("new".to_owned());
        update_segment(&repo, &input).unwrap();
        only_one(&read_index(&repo), "next:");
    }

    #[test]
    fn column_zero_section_comment_between_segments_does_not_hide_later_ones() {
        let (_dir, repo) = fixture_repo();
        let (repo, _) = index_with(
            &repo,
            "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n# --- billing ---\n  billing:\n    status: OK\n    detail: billing.md\n",
        );
        let mut input = update("billing");
        input.status = Some(Status::Audited);
        update_segment(&repo, &input).unwrap();
        assert_eq!(
            reload(&repo).index.arrows[&seg("billing")].status,
            Status::Audited
        );
    }

    #[test]
    fn update_parent_must_be_a_valid_existing_segment() {
        let (_dir, repo) = fixture_repo();
        let before = read_index(&repo);
        let mut bad = update("auth");
        bad.parent = Some("Not An Id".to_owned());
        assert!(matches!(
            update_segment(&repo, &bad).unwrap_err(),
            EditError::InvalidSegmentId(_)
        ));
        let mut ghost = update("auth");
        ghost.parent = Some("ghost".to_owned());
        assert!(matches!(
            update_segment(&repo, &ghost).unwrap_err(),
            EditError::SegmentNotFound(s) if s == "ghost"
        ));
        assert_eq!(read_index(&repo), before);
    }

    #[test]
    fn update_parent_keeps_children_of_old_and_new_parent_in_step() {
        let (_dir, repo) = fixture_repo();
        add_segment(&repo, &add("pay")).unwrap();
        let repo = reload(&repo);

        let mut set = update("pay");
        set.parent = Some("auth".to_owned());
        update_segment(&repo, &set).unwrap();
        let r = reload(&repo);
        assert_eq!(r.index.arrows[&seg("auth")].children, vec![seg("pay")]);
        assert_eq!(r.index.arrows[&seg("pay")].parent, Some(seg("auth")));

        let mut moved = update("pay");
        moved.parent = Some("billing".to_owned());
        update_segment(&r, &moved).unwrap();
        let r = reload(&r);
        assert_eq!(r.index.arrows[&seg("auth")].children, []);
        assert_eq!(r.index.arrows[&seg("billing")].children, vec![seg("pay")]);

        let mut clear = update("pay");
        clear.parent = Some(String::new());
        update_segment(&r, &clear).unwrap();
        let r = reload(&r);
        assert_eq!(r.index.arrows[&seg("billing")].children, []);
        assert_eq!(r.index.arrows[&seg("pay")].parent, None);
    }

    #[test]
    fn four_space_files_get_four_and_eight_space_inserts() {
        let (_dir, repo) = fixture_repo();
        let (repo, _) = index_with(
            &repo,
            "schema_version: 2\narrows:\n    auth:\n        status: MAPPED\n        detail: auth.md\n",
        );
        add_segment(&repo, &add("pay")).unwrap();
        let r = reload(&repo);
        assert!(read_index(&repo).contains("\n    pay:\n        status: UNMAPPED\n"));

        let mut input = update("auth");
        input.next = Some("x".to_owned());
        update_segment(&r, &input).unwrap();
        assert!(read_index(&repo).contains("\n        next: x\n"));
        assert_eq!(
            reload(&repo).index.arrows[&seg("auth")].next.as_deref(),
            Some("x")
        );
    }

    #[test]
    fn six_space_fields_are_matched_per_segment() {
        let (_dir, repo) = fixture_repo();
        let (repo, _) = index_with(
            &repo,
            "schema_version: 2\narrows:\n  auth:\n      status: MAPPED\n      detail: auth.md\n",
        );
        let mut input = update("auth");
        input.next = Some("x".to_owned());
        update_segment(&repo, &input).unwrap();
        assert!(read_index(&repo).contains("\n      next: x\n"));
        assert_eq!(
            reload(&repo).index.arrows[&seg("auth")].next.as_deref(),
            Some("x")
        );
    }

    #[test]
    fn arrows_empty_mapping_with_spacing_or_comment_is_recognised() {
        for first in ["arrows:  {}", "arrows: {}  # none yet", "arrows: # none"] {
            let (_dir, repo) = fixture_repo();
            let repo = write_index(&repo, &format!("schema_version: 2\n{first}\n"));
            add_segment(&repo, &add("first")).unwrap();
            assert!(
                reload(&repo).index.arrows.contains_key(&seg("first")),
                "{first}"
            );
        }
    }

    #[test]
    fn yaml_scalar_escapes_unicode_line_separators() {
        for v in ["a\u{2028}b", "a\u{2029}b", "a\u{85}b"] {
            let q = yaml_scalar(v);
            assert!(q.starts_with('"') && q.is_ascii(), "{v:?} -> {q}");
            let src = format!(
                "schema_version: 2\narrows:\n  a:\n    status: OK\n    detail: a.md\n    next: {q}\n"
            );
            let idx = crate::parse::yaml::load_from_str(&src, Path::new("x")).unwrap();
            assert_eq!(idx.arrows[&seg("a")].next.as_deref(), Some(v));
        }
    }

    #[test]
    fn crlf_file_stays_all_crlf_after_add_segment() {
        let (_dir, repo) = fixture_repo();
        let (repo, _) = index_with(
            &repo,
            "schema_version: 2\r\narrows:\r\n  auth:\r\n    status: MAPPED\r\n    detail: auth.md\r\n",
        );
        let mut input = add("pay");
        input.parent = Some(seg("auth"));
        add_segment(&repo, &input).unwrap();
        let after = read_index(&repo);
        assert_eq!(
            after.matches('\n').count(),
            after.matches("\r\n").count(),
            "{after:?}"
        );
    }

    #[test]
    fn quoted_keys_are_the_same_keys() {
        let (_dir, repo) = fixture_repo();
        let (repo, _) = index_with(
            &repo,
            "schema_version: 2\narrows:\n  \"auth\":\n    status: MAPPED\n    detail: auth.md\n    \"next\": old\n    'drift': d\n",
        );
        let mut input = update("auth");
        input.next = Some("new".to_owned());
        input.drift = Some(String::new());
        update_segment(&repo, &input).unwrap();
        let a = reload(&repo).index.arrows[&seg("auth")].clone();
        assert_eq!((a.next.as_deref(), a.drift), (Some("new"), None));
    }

    #[test]
    fn add_segment_rejects_self_relations() {
        let (_dir, repo) = fixture_repo();
        let before = read_index(&repo);
        let mut own_parent = add("pay");
        own_parent.parent = Some(seg("pay"));
        let mut parent_is_child = add("pay");
        parent_is_child.parent = Some(seg("auth"));
        parent_is_child.children = vec![seg("auth")];
        let mut own_child = add("pay");
        own_child.children = vec![seg("pay")];
        for input in [own_parent, parent_is_child, own_child] {
            let err = add_segment(&repo, &input).unwrap_err();
            assert!(
                matches!(err, EditError::InvalidRelation(_)),
                "{input:?}: {err:?}"
            );
        }
        assert_eq!(read_index(&repo), before);
    }

    #[test]
    fn detail_must_stay_under_docs() {
        let (_dir, repo) = fixture_repo();
        for bad in [
            "../../Cargo.toml",
            "../../.git/x.md",
            "./a/../../../intent/z.md",
        ] {
            let mut input = add("zz");
            input.detail = bad.to_owned();
            let err = add_segment(&repo, &input).unwrap_err();
            assert!(matches!(err, EditError::InvalidDetail(_)), "{bad}: {err:?}");
        }
    }

    // ── pure helpers ────────────────────────────────────────────────────────

    #[test]
    fn yaml_scalar_quotes_only_when_needed() {
        assert_eq!(yaml_scalar("plain"), "plain");
        assert_eq!(yaml_scalar("a: b"), "\"a: b\"");
        assert_eq!(yaml_scalar("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(yaml_scalar("-x"), "\"-x\"");
        assert_eq!(yaml_scalar(""), "\"\"");
    }

    #[test]
    fn build_segment_block_renders_optional_fields() {
        let block = build_segment_block(
            "a",
            "MAPPED",
            "a:b.md",
            &[seg("x"), seg("y")],
            &[seg("c")],
            Some("p"),
        );
        assert_eq!(
            block,
            "  a:\n    status: MAPPED\n    detail: \"a:b.md\"\n    blocks: [x, y]\n    children: [c]\n    parent: p"
        );
    }

    #[test]
    fn insert_into_arrows_appends_when_arrows_is_last() {
        let out = insert_into_arrows("schema_version: 2\narrows:\n  a:\n    status: OK\n", "  b:")
            .unwrap();
        assert_eq!(
            out,
            "schema_version: 2\narrows:\n  a:\n    status: OK\n  b:\n"
        );
    }

    #[test]
    fn patch_segment_scalar_adds_replaces_and_removes() {
        let src = "arrows:\n  a:\n    status: OK\n  b:\n    status: OK\n";
        let added = patch_segment_scalar(src, "a", "next", Some("go")).unwrap();
        assert_eq!(
            added,
            "arrows:\n  a:\n    status: OK\n    next: go\n  b:\n    status: OK\n"
        );
        let replaced = patch_segment_scalar(&added, "a", "next", Some("stop")).unwrap();
        assert!(replaced.contains("    next: stop\n"));
        assert_eq!(
            patch_segment_scalar(&replaced, "a", "next", None).unwrap(),
            src
        );
        assert!(matches!(
            patch_segment_scalar(src, "zzz", "next", Some("x")),
            Err(EditError::SegmentNotFound(s)) if s == "zzz"
        ));
    }

    #[test]
    fn patch_segment_inline_array_sets_and_clears() {
        let src = "arrows:\n  a:\n    status: OK\n";
        let set = patch_segment_inline_array(src, "a", "blocks", &["x", "y"]).unwrap();
        assert!(set.contains("    blocks: [x, y]\n"));
        assert_eq!(
            patch_segment_inline_array(&set, "a", "blocks", &[]).unwrap(),
            src
        );
    }

    #[test]
    fn derive_prefix_from_id_needs_trailing_number() {
        assert_eq!(
            derive_prefix_from_id("AUTH-UI-042").as_deref(),
            Some("AUTH-UI")
        );
        assert_eq!(derive_prefix_from_id("AUTH-UI"), None);
        assert_eq!(derive_prefix_from_id("AUTH"), None);
    }

    #[test]
    fn update_children_unknown_child_is_rejected_and_writes_nothing() {
        let (_dir, repo) = fixture_repo();
        let before = read_index(&repo);
        let mut input = update("auth");
        input.children = Some(vec![seg("ghost")]);
        assert!(matches!(
            update_segment(&repo, &input).unwrap_err(),
            EditError::SegmentNotFound(s) if s == "ghost"
        ));
        assert_eq!(read_index(&repo), before);
    }

    #[test]
    fn update_children_backfills_parent_and_detaches_from_old_parent() {
        let (_dir, repo) = fixture_repo();
        add_segment(&repo, &add("pay")).unwrap();
        let repo = reload(&repo);
        let mut first = update("auth");
        first.children = Some(vec![seg("pay")]);
        update_segment(&repo, &first).unwrap();
        let r = reload(&repo);
        assert_eq!(r.index.arrows[&seg("pay")].parent, Some(seg("auth")));

        let mut second = update("billing");
        second.children = Some(vec![seg("pay")]);
        update_segment(&r, &second).unwrap();
        let r = reload(&r);
        assert_eq!(r.index.arrows[&seg("pay")].parent, Some(seg("billing")));
        assert_eq!(r.index.arrows[&seg("auth")].children, []);
        assert_eq!(r.index.arrows[&seg("billing")].children, vec![seg("pay")]);
    }

    #[test]
    fn update_children_removing_a_child_clears_its_parent() {
        let (_dir, repo) = fixture_repo();
        let mut set = update("auth");
        set.children = Some(vec![seg("billing")]);
        update_segment(&repo, &set).unwrap();
        let r = reload(&repo);
        assert_eq!(r.index.arrows[&seg("billing")].parent, Some(seg("auth")));

        let mut clear = update("auth");
        clear.children = Some(vec![]);
        update_segment(&r, &clear).unwrap();
        let r = reload(&r);
        assert_eq!(r.index.arrows[&seg("auth")].children, []);
        assert_eq!(r.index.arrows[&seg("billing")].parent, None);
    }

    #[test]
    fn update_children_rejects_self_and_a_child_that_is_also_the_parent() {
        let (_dir, repo) = fixture_repo();
        let before = read_index(&repo);
        let mut both = update("auth");
        both.children = Some(vec![seg("billing")]);
        both.parent = Some("billing".to_owned());
        assert!(matches!(
            update_segment(&repo, &both).unwrap_err(),
            EditError::InvalidRelation(_)
        ));
        let mut own = update("auth");
        own.children = Some(vec![seg("auth")]);
        assert!(matches!(
            update_segment(&repo, &own).unwrap_err(),
            EditError::InvalidRelation(_)
        ));
        assert_eq!(read_index(&repo), before);
    }
}
