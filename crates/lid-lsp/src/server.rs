//! The LSP server type.
//!
//! `LidServer` implements [`tower_lsp::LanguageServer`]. State that
//! the handlers consult (the [`DocStore`] and the live-reloadable
//! [`LidRepo`]) lives on the server itself so the impl methods stay
//! short and the unit-testable logic sits in `crate::handlers`.
//!
//! ## Live reload
//!
//! The repo is kept in an `Arc` inside an `RwLock` so it can be swapped on
//! reload without blocking in-flight handlers. It is first discovered in
//! `initialized` from the workspace root (or on the first request), then
//! reloaded on:
//!
//! * **`didSave`** — the editor flushed a buffer to disk;
//! * **`workspace/didChangeWatchedFiles`** — something outside the editor
//!   (an AI agent, `git checkout`) changed files. Watchers for every file
//!   a finding can come from are registered in `initialized`
//!   ([`watcher_globs`]) and on each load ([`evidence_globs`]).
//!
//! Both go through one trailing debounce ([`RELOAD_DEBOUNCE`]) with a
//! generation counter, so a burst of events causes one reload and an older
//! reload never overwrites a newer one.
//!
//! ## Navigator
//!
//! The Intent Navigator's protocol (see [`crate::navigator`]) rides on the
//! same repo: `lid/graph` reads the current snapshot, and each
//! `lid.navigator.*` command edits files on disk under `edit_lock`, then
//! reloads through the path above, so diagnostics, `lid/checkSummary` and
//! `lid/graphChanged` follow an edit as they follow any other change.
//! `lid/graphChanged` is sent after every successful reload or discovery.
//!
//! ## Diagnostics
//!
//! Every load runs `lid-core`'s full check suite and publishes each finding
//! on its file, open or not (see `handlers::workspace_diagnostics`). Open
//! buffers add the per-buffer producers' diagnostics, which see unsaved
//! edits. When loading fails (say `index.yaml` no longer parses), one
//! `load` error replaces the findings, as in `lidc check`; the per-buffer
//! producers keep using the last good snapshot.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, PoisonError};
use std::time::Duration;

use lid_core::checks::{CheckId, Finding};
use lid_core::git::GitDirs;
use lid_core::lost_links::BaseCache;
use lid_core::settings::EvidenceError;
use lid_core::{DocStore, LidError, LidRepo};
use tokio::sync::{Mutex, OnceCell, RwLock};
use tower_lsp::jsonrpc::{Error, Result};
use tower_lsp::lsp_types::{
    CodeActionKind, CodeActionOptions, CodeActionParams, CodeActionProviderCapability,
    CodeActionResponse, CodeLens, CodeLensOptions, CodeLensParams, CompletionOptions,
    CompletionParams, CompletionResponse, DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
    DidChangeWatchedFilesRegistrationOptions, DidCloseTextDocumentParams,
    DidOpenTextDocumentParams, DidSaveTextDocumentParams, DocumentLink, DocumentLinkOptions,
    DocumentLinkParams, DocumentSymbolParams, DocumentSymbolResponse, ExecuteCommandOptions,
    ExecuteCommandParams, FileSystemWatcher, GlobPattern, GotoDefinitionParams,
    GotoDefinitionResponse, Hover, HoverParams, HoverProviderCapability, InitializeParams,
    InitializeResult, InitializedParams, Location, MessageType, OneOf, PrepareRenameResponse,
    ReferenceParams, Registration, RelativePattern, RenameOptions, RenameParams,
    SemanticTokensFullOptions, SemanticTokensOptions, SemanticTokensParams,
    SemanticTokensRangeParams, SemanticTokensRangeResult, SemanticTokensResult,
    SemanticTokensServerCapabilities, ServerCapabilities, ServerInfo, SymbolInformation,
    TextDocumentPositionParams, TextDocumentSyncCapability, TextDocumentSyncKind, Unregistration,
    Url, WorkDoneProgressOptions, WorkspaceEdit, WorkspaceSymbolParams,
};
use tower_lsp::{Client, LanguageServer};

use crate::handlers;
use crate::handlers::check_summary::{self, CheckSummary, CheckSummaryParams};
use crate::handlers::workspace_diagnostics::{self as wsd, WorkspaceDiagnostic, WorkspaceMap};
use crate::navigator::{self, COMMANDS, Command, GraphChanged, GraphParams, PROTOCOL_VERSION};

/// How long reload waits for further saves or file events before running.
/// Below what people notice after a save, above a client's batch of
/// watcher events.
const RELOAD_DEBOUNCE: Duration = Duration::from_millis(300);

/// The `warning` of a Navigator command whose edit was written but whose
/// reload afterwards failed.
const RELOAD_FAILED_WARNING: &str = "the edit was written, but reloading the project after it failed (see the lid-lsp log); diagnostics may be out of date until the next reload";

/// What became of a reload request.
#[derive(Debug, PartialEq, Eq)]
enum Reload {
    Applied,
    /// A newer reload was requested while this one loaded.
    Superseded,
    /// Nothing to load: the repo root is not known yet.
    Skipped,
    /// The load task panicked. The previous snapshot still serves the
    /// editor features and its published findings stay, but `lid/graph`
    /// answers the load error until a load succeeds.
    Panicked,
}

/// How the server loads the repo: [`load`], or a stand-in in tests.
type Loader = fn(&Path, &StdMutex<BaseCache>) -> Load;

/// The outcome of loading the repo and running every check.
enum Load {
    /// The repo, its findings, and with `settings.base` where git keeps
    /// its refs.
    Loaded(Box<LidRepo>, WorkspaceMap, Option<GitDirs>),
    /// No `docs/arrows/index.yaml` at or above the start path.
    NotALidRepo,
    /// The repo at `root` failed to load: the error as diagnostics.
    Failed {
        root: PathBuf,
        map: WorkspaceMap,
        /// The load error's text.
        message: String,
    },
}

/// Discover the repo above `start` and run its checks: the project's
/// `settings.checks` (or all), with what `settings.base` and
/// `settings.results` add, less what `settings.baseline` records. The base
/// project is taken from `base_cache` while `settings.base` names the same
/// commit. Blocking: call it from `spawn_blocking`.
fn load(start: &Path, base_cache: &StdMutex<BaseCache>) -> Load {
    match LidRepo::discover(start) {
        Ok(repo) => {
            let mut findings: Vec<Finding> = lid_core::settings::run_checks(&repo, None);
            let base = {
                // A load that panicked with the lock held left a whole
                // cache entry or none: still usable.
                let mut cache = base_cache.lock().unwrap_or_else(PoisonError::into_inner);
                lid_core::settings::base_findings_cached(&repo, &mut cache)
            };
            // Results or a revision that cannot be read add none of their
            // findings; the others are still shown, and one more says why,
            // since `lidc check` fails on it.
            let mut unapplied = Vec::new();
            for extra in [base, lid_core::settings::results_findings(&repo)] {
                match extra {
                    Ok(more) => findings.extend(more),
                    Err(e) => {
                        tracing::warn!(error = %e, "setting not applied");
                        unapplied.push(unapplied_evidence(&repo, &e));
                    }
                }
            }
            if let Some(path) = repo.settings().baseline {
                // A baseline that cannot be read hides nothing: every finding
                // is shown rather than none, and one more says why, since
                // `lidc check` stops on it.
                match lid_core::settings::split_by_baseline(&repo, findings.clone(), &path) {
                    Ok(split) => findings = split.new,
                    Err(e) => {
                        tracing::warn!(error = %e, "settings.baseline not applied");
                        findings.push(unreadable_baseline(&repo, &e));
                    }
                }
            }
            // After the baseline, which cannot hide them.
            findings.extend(unapplied);
            let map = wsd::group_findings(&repo.root, &findings);
            let git = repo.settings().base.is_some().then(|| {
                lid_core::git::git_dirs(&repo.root)
                    .inspect_err(
                        |e| tracing::warn!(error = %e, "the base's git refs are not watched"),
                    )
                    .ok()
            });
            Load::Loaded(Box::new(repo), map, git.flatten())
        }
        Err(LidError::NotALidRepo { .. }) => Load::NotALidRepo,
        Err(e) => {
            tracing::warn!(error = %e, "LID repo failed to load");
            match LidRepo::find_root(start) {
                Ok(root) => {
                    let map = wsd::load_error_diagnostics(&root, &e);
                    Load::Failed {
                        root,
                        map,
                        message: e.to_string(),
                    }
                }
                Err(root_err) => {
                    tracing::warn!(error = %root_err, "no LID repo root for the load error");
                    Load::NotALidRepo
                }
            }
        }
    }
}

/// The `schema` error on `index.yaml`'s `baseline:` line for a
/// `settings.baseline` that cannot be applied: the editor then shows every
/// finding, while `lidc check` stops with this error.
fn unreadable_baseline(repo: &LidRepo, error: &lid_core::settings::ApplyBaselineError) -> Finding {
    settings_error(
        repo,
        "baseline",
        format!(
            "settings.baseline is not applied ({error}), so every finding is shown; `lidc check` fails on this"
        ),
        "point settings.baseline at a baseline file, or write one with `lidc check --write-baseline`",
    )
}

/// The `schema` error on `index.yaml`'s `results:` or `base:` line for a
/// `settings.results` or `settings.base` that cannot be applied: the editor
/// then shows the other findings without its, while `lidc check` fails on
/// this error.
fn unapplied_evidence(repo: &LidRepo, error: &EvidenceError) -> Finding {
    let (key, check, remediation) = match error {
        EvidenceError::Base { .. } => (
            "base",
            CheckId::LostLinks,
            "point settings.base at a revision git can read",
        ),
        EvidenceError::Results(_) | EvidenceError::Outside { .. } => (
            "results",
            CheckId::ProvenCoverage,
            "run the tests so the JUnit files exist, or fix settings.results",
        ),
    };
    settings_error(
        repo,
        key,
        format!(
            "{error}; not applied, so its {check} findings are not shown; `lidc check` fails on this"
        ),
        remediation,
    )
}

/// A `schema` error with `message` on the line of `key` in `index.yaml`'s
/// `settings:` block (see [`settings_key_line`]).
fn settings_error(repo: &LidRepo, key: &str, message: String, remediation: &str) -> Finding {
    let index = repo.root.join("docs").join("arrows").join("index.yaml");
    let line = std::fs::read_to_string(&index)
        .ok()
        .and_then(|text| settings_key_line(&text, key));
    Finding {
        check: CheckId::Schema,
        severity: lid_core::checks::Severity::Error,
        category: lid_core::checks::Category::Schema,
        message,
        location: Some(lid_core::checks::Location { path: index, line }),
        spec: None,
        remediation: Some(remediation.to_owned()),
        related: Vec::new(),
    }
}

/// The 1-based line of `key:` in the top-level `settings:` block of
/// `index.yaml`'s `text`, else the `settings:` line itself (a flow mapping
/// such as `settings: {baseline: x}` has no line of its own for the key).
fn settings_key_line(text: &str, key: &str) -> Option<usize> {
    let mut in_settings = false;
    let mut settings_line = None;
    for (i, line) in text.lines().enumerate() {
        if !line.starts_with([' ', '\t', '#']) && !line.trim().is_empty() {
            in_settings = yaml_key(line) == Some("settings");
            if in_settings && settings_line.is_none() {
                settings_line = Some(i + 1);
            }
            continue;
        }
        if in_settings && yaml_key(line) == Some(key) {
            return Some(i + 1);
        }
    }
    settings_line
}

/// The mapping key `line` opens, unquoted.
fn yaml_key(line: &str) -> Option<&str> {
    let (key, _) = line.trim().split_once(':')?;
    let key = key.trim_end();
    Some(
        ['"', '\'']
            .iter()
            .find_map(|q| key.strip_prefix(*q)?.strip_suffix(*q))
            .unwrap_or(key),
    )
}

/// The file behind `uri`, resolved the way `lid-core` resolves the repo
/// root, so an open file and a finding about it compare equal (a client may
/// say `/var/...` where the root is `/private/var/...`).
fn canonical_path(uri: &Url) -> Option<PathBuf> {
    let path = uri.to_file_path().ok()?;
    // A file not yet saved: resolve its folder, which may exist.
    let canonical = std::fs::canonicalize(&path).ok().or_else(|| {
        let dir = std::fs::canonicalize(path.parent()?).ok()?;
        Some(dir.join(path.file_name()?))
    });
    Some(canonical.unwrap_or(path))
}

/// Whether an edit of the file at `path` can change `staleness`: the
/// stamps file, a spec file, or a test file.
fn affects_staleness(repo: &LidRepo, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(&repo.root) else {
        return false;
    };
    rel == Path::new(lid_core::stamp::STAMPS_PATH)
        || repo.specs.iter().any(|f| repo.root.join(&f.path) == path)
        || lid_core::parse::source::PathClassifier::from_arrow_docs(&repo.arrow_docs).classify(rel)
            == lid_core::model::CitationKind::Test
}

/// The `staleness` diagnostics of `repo` with every open buffer of `store`
/// read in place of its file, as the last load's would be: none when the
/// project's settings leave the check out, less what the baseline records.
/// Blocking: call it from `spawn_blocking`.
fn live_staleness(repo: &LidRepo, docs: &[Arc<lid_core::store::Document>]) -> WorkspaceMap {
    if !lid_core::settings::runs_by_default(repo, CheckId::Staleness) {
        return WorkspaceMap::new();
    }
    let buffers: lid_core::stamp::Buffers = docs
        .iter()
        .filter_map(|doc| {
            let path = canonical_path(&Url::parse(&doc.uri).ok()?)?;
            Some((path, doc.text.as_str().to_owned()))
        })
        .collect();
    let mut findings = lid_core::stamp::staleness_with(repo, &buffers);
    if let Some(path) = repo.settings().baseline {
        // As in `load`: a baseline that cannot be read hides nothing. Debug
        // level, as this runs on every edit; the load warns once.
        match lid_core::settings::split_by_baseline(repo, findings.clone(), &path) {
            Ok(split) => findings = split.new,
            Err(e) => tracing::debug!(error = %e, "settings.baseline not applied"),
        }
    }
    wsd::group_findings(&repo.root, &findings)
}

/// `workspace` with its `staleness` entries replaced by `live`.
fn with_live(
    workspace: &[WorkspaceDiagnostic],
    live: Option<&Vec<WorkspaceDiagnostic>>,
) -> Vec<WorkspaceDiagnostic> {
    workspace
        .iter()
        .filter(|w| w.check != Some(CheckId::Staleness))
        .chain(live.into_iter().flatten())
        .cloned()
        .collect()
}

/// The per-buffer producers' diagnostics for the open buffer `text`.
fn buffer_diagnostics(
    repo: &LidRepo,
    uri: &Url,
    text: &str,
) -> Vec<tower_lsp::lsp_types::Diagnostic> {
    let path = canonical_path(uri).unwrap_or_else(|| PathBuf::from(uri.path()));
    if is_spec_buffer(uri) {
        handlers::diagnostics::diagnostics_for_spec_buffer(repo, &path, text)
    } else {
        handlers::diagnostics::diagnostics_for_buffer(repo, &path, text)
    }
}

/// [`buffer_diagnostics`] on the blocking pool: it reads the file system
/// (the baseline, ignore files), which must not stall the server's tasks.
async fn buffer_diagnostics_async(
    repo: &Arc<LidRepo>,
    uri: &Url,
    text: &str,
) -> Vec<tower_lsp::lsp_types::Diagnostic> {
    let (repo, uri, text) = (Arc::clone(repo), uri.clone(), text.to_owned());
    match tokio::task::spawn_blocking(move || buffer_diagnostics(&repo, &uri, &text)).await {
        Ok(diagnostics) => diagnostics,
        Err(e) => {
            tracing::error!(error = %e, "buffer diagnostics task failed — showing none");
            Vec::new()
        }
    }
}

/// Whether `uri` is a file a load of `repo` does not read: JSON or code,
/// not its baseline, and not one the citation scan reads. Every other kind
/// of file (Markdown, YAML, `settings.results`, git refs) counts as read,
/// wherever it is. Blocking.
fn is_unread(repo: &LidRepo, uri: &Url) -> bool {
    let Ok(path) = uri.to_file_path() else {
        return false;
    };
    let path = canonical_through_ancestor(&path);
    (lid_core::parse::source::is_json(&path) || has_code_extension(&path))
        && repo
            .settings()
            .baseline
            .is_none_or(|b| repo.root.join(b) != path)
        && !lid_core::parse::source::would_scan(&repo.root, &path)
}

/// `path` with its deepest existing ancestor canonicalized, so a file in a
/// deleted folder, named through a symlink, still lies under the root.
fn canonical_through_ancestor(path: &Path) -> PathBuf {
    path.ancestors()
        .find_map(|dir| {
            let canonical = std::fs::canonicalize(dir).ok()?;
            let rest = path.strip_prefix(dir).ok()?;
            Some(canonical.join(rest))
        })
        .unwrap_or_else(|| path.to_path_buf())
}

/// Whether `path` has an extension `lid-core` counts as code.
fn has_code_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| lid_core::parse::source::CODE_EXTENSIONS.contains(&e))
}

fn is_spec_buffer(uri: &Url) -> bool {
    uri.path().ends_with("-specs.md")
}

/// `docs/arrows/index.yaml`. `IntelliJ` maps every `index.yaml` (and every
/// YAML file) to the server, so the path decides, not the file name.
fn is_index_buffer(uri: &Url) -> bool {
    uri.path().ends_with("/docs/arrows/index.yaml")
}

/// An arrow doc: a Markdown file under `docs/arrows/`.
fn is_arrow_doc_buffer(uri: &Url) -> bool {
    let path = uri.path();
    std::path::Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        && path.contains("/docs/arrows/")
}

/// The files whose change on disk can change a finding, as watcher globs:
/// Markdown, the YAML under `docs/arrows/` (`index.yaml`, `stamps.yaml`),
/// JSON (`spec_ids` citations, a baseline), every extension `lid-core`
/// counts as code, and every file `lid-core` counts as a test by its path,
/// whatever its extension. The test and code paths the arrow docs declare
/// are in [`evidence_globs`].
fn watcher_globs() -> Vec<String> {
    [
        "**/*.md",
        "**/docs/arrows/*.yaml",
        "**/*.json",
        "**/tests/**",
        "**/test/**",
        "**/evals/**",
        "**/*.test.*",
        "**/*.spec.*",
        "**/*_test.*",
        "**/test_*",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain(
        lid_core::parse::source::CODE_EXTENSIONS
            .iter()
            .map(|ext| format!("**/*.{ext}")),
    )
    .collect()
}

/// `path` as a glob that matches only itself: each metacharacter that can
/// open a pattern (`*`, `?`, `[`, `{`, `}`) sits alone in a class. A `]` is
/// literal once no `[` is left open.
fn glob_literal(path: &str) -> String {
    let mut glob = String::with_capacity(path.len());
    for ch in path.chars() {
        if matches!(ch, '*' | '?' | '[' | '{' | '}') {
            glob.extend(['[', ch, ']']);
        } else {
            glob.push(ch);
        }
    }
    glob
}

/// The registration ID of [`evidence_globs`]' watchers.
const EVIDENCE_WATCHER: &str = "lid-evidence-watcher";

/// A file watcher's glob.
#[derive(Debug, Clone, PartialEq, Eq)]
enum WatchGlob {
    /// A glob matched against the workspace's files.
    Workspace(String),
    /// `pattern` under the directory `dir`, which is taken literally and
    /// may lie outside the workspace.
    Under { dir: PathBuf, pattern: &'static str },
}

impl WatchGlob {
    /// The glob as one string, the directory of [`Self::Under`] escaped
    /// with [`glob_literal`].
    fn plain(&self) -> String {
        match self {
            Self::Workspace(glob) => glob.clone(),
            Self::Under { dir, pattern } => Path::new(&glob_literal(&dir.to_string_lossy()))
                .join(pattern)
                .to_string_lossy()
                .into_owned(),
        }
    }
}

/// `pattern`, a `settings.results` entry, as a glob matching the files
/// `lid-core` reads for it: the components before the first with a glob
/// character are literal ([`lid_core::junit::is_glob`]), so a path with
/// none names one file.
fn results_glob(pattern: &str) -> String {
    let mut literal = true;
    pattern
        .split('/')
        // `lid-core` skips `.` components.
        .filter(|part| !part.is_empty() && *part != ".")
        .map(|part| {
            literal &= !lid_core::junit::is_glob(part);
            if literal {
                glob_literal(part)
            } else {
                part.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// What the project reads that only its own files name, as watcher globs:
/// the test and code paths its arrow docs declare, which hold citations in
/// files of any extension; the JUnit files `settings.results` names; and
/// with `settings.base` the git refs that can move it, under their
/// directories in `git` (a linked worktree or a submodule keeps them
/// outside the workspace). A change there reloads the project, so
/// re-running the tests or moving the base refreshes `proven-coverage` and
/// `lost-links`.
fn evidence_globs(repo: &LidRepo, git: Option<&GitDirs>) -> Vec<WatchGlob> {
    let settings = repo.settings();
    let classifier = lid_core::parse::source::PathClassifier::from_arrow_docs(&repo.arrow_docs);
    let mut globs: Vec<WatchGlob> = classifier
        .declared()
        .map(|p| glob_literal(&p.to_string_lossy()))
        .flat_map(|p| [format!("**/{p}"), format!("**/{p}/**")])
        .map(WatchGlob::Workspace)
        .collect();
    // Relative to the project root, which may sit anywhere in the
    // workspace: `lid-core` takes no absolute entry.
    globs.extend(
        settings
            .results
            .iter()
            .map(|p| WatchGlob::Workspace(format!("**/{}", results_glob(p)))),
    );
    if settings.base.is_some() {
        match git {
            Some(git) => globs.extend([
                WatchGlob::Under {
                    dir: git.git_dir.clone(),
                    pattern: "HEAD",
                },
                WatchGlob::Under {
                    dir: git.common_dir.join("refs"),
                    pattern: "**",
                },
                WatchGlob::Under {
                    dir: git.common_dir.clone(),
                    pattern: "packed-refs",
                },
            ]),
            // Git could not say: where a plain checkout keeps them.
            None => globs.extend(
                ["**/.git/HEAD", "**/.git/refs/**", "**/.git/packed-refs"]
                    .map(|g| WatchGlob::Workspace(g.to_owned())),
            ),
        }
    }
    globs
}

/// `glob` as a watcher. A client matches a plain glob only inside the
/// workspace, so one under a directory, which may lie outside it, becomes
/// a pattern relative to that directory when the client takes those.
fn watcher(glob: &WatchGlob, relative_patterns: bool) -> FileSystemWatcher {
    let relative = match glob {
        WatchGlob::Under { dir, pattern } if relative_patterns => Url::from_directory_path(dir)
            .ok()
            .map(|base| RelativePattern {
                base_uri: OneOf::Right(base),
                pattern: (*pattern).to_owned(),
            }),
        _ => None,
    };
    FileSystemWatcher {
        glob_pattern: relative
            .map_or_else(|| GlobPattern::String(glob.plain()), GlobPattern::Relative),
        kind: None,
    }
}

/// The language server: a handle on [`State`], which a spawned reload can
/// share without holding up tower-lsp's dispatch loop.
#[derive(Debug)]
pub struct LidServer {
    state: Arc<State>,
}

impl std::ops::Deref for LidServer {
    type Target = State;
    fn deref(&self) -> &State {
        &self.state
    }
}

#[derive(Debug)]
pub struct State {
    client: Client,
    store: DocStore,
    /// Current LID repository snapshot. Wrapped in `Arc` so handlers
    /// can clone a cheap reference without holding the lock across I/O.
    repo: RwLock<Option<Arc<LidRepo>>>,
    /// Path used as the starting hint for repo discovery, cached on
    /// first successful load so reloads know where to look.
    repo_root: OnceCell<PathBuf>,
    /// Whether the client accepts snippet completions, from `initialize`.
    /// The LSP spec forbids sending snippets to a client that did not say so.
    snippet_support: AtomicBool,
    /// Whether the client takes relative watcher patterns, from `initialize`.
    relative_pattern_support: AtomicBool,
    /// Whether the client accepts `workspace/codeLens/refresh`, from `initialize`.
    code_lens_refresh: AtomicBool,
    /// Whether the client asked for `lid/checkSummary`
    /// (`initializationOptions.checkSummary`), from `initialize`.
    check_summary: AtomicBool,
    /// The last `lid/checkSummary` sent, so an unchanged one is not resent.
    last_summary: Mutex<Option<CheckSummaryParams>>,
    /// The full check suite's diagnostics from the last load, by file.
    workspace_diags: RwLock<WorkspaceMap>,
    /// The `staleness` diagnostics computed from the open buffers, which
    /// replace the last load's: a stamped spec or its test block edited and
    /// not yet saved shows as stale, and undoing the edit clears it.
    live_staleness: RwLock<WorkspaceMap>,
    /// Bumped by every reload request; a reload only applies its result
    /// while it is still the latest.
    reload_gen: AtomicU64,
    /// Held while computing and sending diagnostics, so publishes reach the
    /// client in the order their inputs were read. A reload runs alongside
    /// the handlers: without this, its publish of an open buffer, computed
    /// from text read before an edit, could land after the edit's own
    /// publish and leave stale diagnostics.
    publish_lock: Mutex<()>,
    /// Serializes Navigator edits: each reads `index.yaml`, patches it and
    /// writes it back, so two at once would lose one.
    edit_lock: Mutex<()>,
    /// The error of the last load while it is failing; `lid/graph` answers
    /// with it instead of the last good snapshot.
    last_load_error: Mutex<Option<String>>,
    /// The client's workspace root, from `initialize`: where to discover
    /// the repo before any file is opened.
    workspace_root: OnceCell<PathBuf>,
    /// The workspace root resolved (as `lid-core` resolves paths) and as
    /// the client spells it, so files are published under the client's
    /// spelling (`/var/...`, not `/private/var/...`).
    client_root: OnceCell<(PathBuf, PathBuf)>,
    /// The `settings.base` project of the last load, by the commit it
    /// named: a reload that has not moved it skips `git archive`.
    base_cache: Arc<StdMutex<BaseCache>>,
    /// The [`evidence_globs`] registered with the client, so they are
    /// registered again only when they change.
    evidence_watchers: Arc<Mutex<Vec<WatchGlob>>>,
    /// Loads the repo; [`load`] but in tests.
    loader: Loader,
}

impl LidServer {
    pub(crate) fn new(client: Client) -> Self {
        Self::with_loader(client, load)
    }

    /// Run `f` on a blocking thread with the server state. For handlers
    /// that read files from disk (references, rename and code actions read
    /// every file citing a spec), so a large project does not hold up an
    /// async worker serving other requests.
    async fn blocking<T: Send + 'static>(
        &self,
        f: impl FnOnce(&State) -> T + Send + 'static,
    ) -> Result<T> {
        let state = Arc::clone(&self.state);
        tokio::task::spawn_blocking(move || f(&state))
            .await
            .map_err(|e| internal(format!("request task failed: {e}")))
    }

    fn with_loader(client: Client, loader: Loader) -> Self {
        Self {
            state: Arc::new(State::new(client, loader)),
        }
    }

    /// Reload after a save or a file change, debounced in a spawned task so
    /// the notification returns at once: wait [`RELOAD_DEBOUNCE`], and give
    /// up if another reload was requested meanwhile, or once loaded if one
    /// was requested while loading.
    fn schedule_reload(&self) {
        let generation = self.reload_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let state = Arc::clone(&self.state);
        tokio::spawn(async move { state.reload(generation).await });
    }
}

impl State {
    fn new(client: Client, loader: Loader) -> Self {
        Self {
            client,
            loader,
            store: DocStore::new(),
            repo: RwLock::new(None),
            repo_root: OnceCell::new(),
            snippet_support: AtomicBool::new(false),
            relative_pattern_support: AtomicBool::new(false),
            code_lens_refresh: AtomicBool::new(false),
            check_summary: AtomicBool::new(false),
            last_summary: Mutex::new(None),
            live_staleness: RwLock::new(WorkspaceMap::new()),
            workspace_diags: RwLock::new(WorkspaceMap::new()),
            reload_gen: AtomicU64::new(0),
            publish_lock: Mutex::new(()),
            edit_lock: Mutex::new(()),
            last_load_error: Mutex::new(None),
            workspace_root: OnceCell::new(),
            client_root: OnceCell::new(),
            base_cache: Arc::new(StdMutex::new(BaseCache::default())),
            evidence_watchers: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Load the repo above `start` on a blocking thread.
    async fn load_blocking(
        &self,
        start: PathBuf,
    ) -> std::result::Result<Load, tokio::task::JoinError> {
        let cache = Arc::clone(&self.base_cache);
        let loader = self.loader;
        tokio::task::spawn_blocking(move || loader(&start, &cache)).await
    }

    /// Watch what only `repo`'s own files name ([`evidence_globs`]),
    /// replacing the watchers registered for the previous load. Spawned, like the other client requests: awaiting
    /// one in a handler blocks the dispatch loop that delivers its answer.
    fn watch_evidence(&self, repo: &LidRepo, git: Option<&GitDirs>) {
        let globs = evidence_globs(repo, git);
        let relative_patterns = self.relative_pattern_support.load(Ordering::Relaxed);
        let client = self.client.clone();
        let registered = Arc::clone(&self.evidence_watchers);
        tokio::spawn(async move {
            let mut registered = registered.lock().await;
            if *registered == globs {
                return;
            }
            if !registered.is_empty() {
                let gone = Unregistration {
                    id: EVIDENCE_WATCHER.to_owned(),
                    method: "workspace/didChangeWatchedFiles".to_owned(),
                };
                if let Err(e) = client.unregister_capability(vec![gone]).await {
                    tracing::warn!(error = %e, "could not unregister the evidence watchers");
                }
            }
            registered.clear();
            if globs.is_empty() {
                return;
            }
            let watchers = globs
                .iter()
                .map(|glob| watcher(glob, relative_patterns))
                .collect();
            let opts = DidChangeWatchedFilesRegistrationOptions { watchers };
            let reg = Registration {
                id: EVIDENCE_WATCHER.to_owned(),
                method: "workspace/didChangeWatchedFiles".to_owned(),
                register_options: serde_json::to_value(opts).ok(),
            };
            // A client that cannot register watchers is not asked again
            // until the globs change.
            if let Err(e) = client.register_capability(vec![reg]).await {
                tracing::warn!(error = %e, "could not register the evidence watchers");
            }
            *registered = globs;
        });
    }

    // ── Repo access ────────────────────────────────────────────────────────────

    /// Return the current repo snapshot (cheap `Arc` clone). If no repo
    /// has been discovered yet, attempt discovery using `hint` as the
    /// starting path. Returns `None` when the URI is not a file path or
    /// no LID repo exists above it.
    async fn get_repo(&self, hint: &Url) -> Option<Arc<LidRepo>> {
        // Fast path: already loaded.
        {
            let guard = self.repo.read().await;
            if guard.is_some() {
                return guard.clone();
            }
        }

        // Slow path: first discovery.
        let Ok(path) = hint.to_file_path() else {
            tracing::debug!(uri = %hint, "uri is not a file path; skipping repo discovery");
            return None;
        };
        self.discover_and_store(path).await
    }

    /// Load the repo above `hint` on a blocking thread, store it and
    /// publish its findings. A load error is published in their place;
    /// `None` is returned unless a repo loaded.
    async fn discover_and_store(&self, hint: PathBuf) -> Option<Arc<LidRepo>> {
        let generation = self.reload_gen.load(Ordering::SeqCst);
        let loaded = self.load_blocking(hint).await;
        // A reload requested meanwhile, or another discovery that already
        // stored a repo, has newer state: keep it. Checked under
        // publish_lock and held through the store and publish, as in
        // `reload_now`.
        let publishing = self.publish_lock.lock().await;
        if self.reload_gen.load(Ordering::SeqCst) != generation || self.repo.read().await.is_some()
        {
            return self.repo.read().await.clone();
        }
        match loaded {
            Ok(Load::Loaded(repo, map, git)) => {
                tracing::info!(root = ?repo.root, "LID repo discovered");
                *self.last_load_error.lock().await = None;
                self.watch_evidence(&repo, git.as_ref());
                let arc = self.store_repo(repo).await;
                // A second first-discovery (two requests racing) finds the
                // same findings: publish only what changed.
                let summary = self.summarize(&map);
                self.publish_workspace_locked(map, true, summary).await;
                drop(publishing);
                self.send_graph_changed().await;
                Some(arc)
            }
            Ok(Load::NotALidRepo) => {
                // Under the lock, in order with a reload's publishes.
                self.send_summary(check_summary::no_project()).await;
                None
            }
            Ok(Load::Failed { root, map, message }) => {
                *self.last_load_error.lock().await = Some(message);
                // Remember the root so saves reload it once it is fixed.
                let _ = self.repo_root.get_or_init(|| async { root }).await;
                // Requests retry discovery while there is no repo; publish
                // the error once, not on every hover.
                let summary = self.summarize(&map);
                self.publish_workspace_locked(map, true, summary).await;
                drop(publishing);
                self.send_graph_changed().await;
                None
            }
            Err(e) => {
                // A defect in loading: say so in the status bar rather than
                // leave it waiting for a first check that never comes.
                tracing::error!(error = %e, "LID repo discovery task panicked");
                let summary = check_summary::internal_error();
                *self.last_load_error.lock().await = summary.message.clone();
                self.send_summary(summary).await;
                None
            }
        }
    }

    async fn store_repo(&self, repo: Box<LidRepo>) -> Arc<LidRepo> {
        let _ = self
            .repo_root
            .get_or_init(|| async { repo.root.clone() })
            .await;
        let arc = Arc::from(repo);
        *self.repo.write().await = Some(Arc::clone(&arc));
        arc
    }

    /// The reload requested as `generation` by [`LidServer::schedule_reload`].
    async fn reload(&self, generation: u64) {
        let current = || self.reload_gen.load(Ordering::SeqCst) == generation;
        tokio::time::sleep(RELOAD_DEBOUNCE).await;
        if !current() {
            return;
        }
        self.reload_now(generation).await;
    }

    /// Load the repo again without waiting, and apply the result unless a
    /// newer reload was requested meanwhile.
    async fn reload_now(&self, generation: u64) -> Reload {
        let current = || self.reload_gen.load(Ordering::SeqCst) == generation;
        let Some(root) = self
            .repo_root
            .get()
            .or_else(|| self.workspace_root.get())
            .cloned()
        else {
            tracing::debug!("reload skipped: repo root not yet known");
            return Reload::Skipped;
        };
        let loaded = match self.load_blocking(root).await {
            Ok(loaded) => loaded,
            Err(e) => {
                tracing::error!(error = %e, "repo reload task panicked — keeping previous snapshot");
                let _publishing = self.publish_lock.lock().await;
                if !current() {
                    return Reload::Superseded;
                }
                // A failed load, like `Load::Failed`: the snapshot may be
                // behind an edit just written, so lid/graph must not draw it.
                let summary = check_summary::internal_error();
                *self.last_load_error.lock().await = summary.message.clone();
                self.send_summary(summary).await;
                return Reload::Panicked;
            }
        };
        // The generation check, the store and the publish are one step under
        // publish_lock: checked first and stored later, a reload that a newer
        // one overtook in between would store its older snapshot over the
        // newer one (formal/lid-lsp/LspReload.tla, NoOlderOverwrite).
        let publishing = self.publish_lock.lock().await;
        if !current() {
            return Reload::Superseded;
        }
        match loaded {
            Load::Loaded(repo, map, git) => {
                tracing::info!(root = ?repo.root, "LID repo reloaded");
                *self.last_load_error.lock().await = None;
                self.watch_evidence(&repo, git.as_ref());
                self.store_repo(repo).await;
                let summary = self.summarize(&map);
                self.publish_workspace_locked(map, false, summary).await;
                self.send_graph_changed().await;
            }
            // `index.yaml` is gone: this is no longer a LID repo. Drop the
            // snapshot too, or open buffers keep its diagnostics.
            Load::NotALidRepo => {
                *self.last_load_error.lock().await = None;
                *self.repo.write().await = None;
                self.publish_workspace_locked(
                    WorkspaceMap::new(),
                    false,
                    check_summary::no_project(),
                )
                .await;
                self.send_graph_changed().await;
            }
            Load::Failed { map, message, .. } => {
                *self.last_load_error.lock().await = Some(message);
                let summary = self.summarize(&map);
                self.publish_workspace_locked(map, false, summary).await;
                self.send_graph_changed().await;
            }
        }
        drop(publishing);
        self.refresh_code_lenses();
        Reload::Applied
    }

    /// Tell the client to re-request `lid/graph`.
    async fn send_graph_changed(&self) {
        self.client
            .send_notification::<GraphChanged>(serde_json::json!({}))
            .await;
    }

    // ── Navigator ──────────────────────────────────────────────────────────────

    /// The repo for a Navigator request: the loaded one, else discovered
    /// from `root`, else from the workspace root. The error is the load
    /// error, or "not a LID project".
    async fn navigator_repo(&self, root: Option<&Url>) -> Result<Arc<LidRepo>> {
        if let Some(repo) = self.repo.read().await.clone() {
            return Ok(repo);
        }
        let hint = root
            .and_then(|u| u.to_file_path().ok())
            .or_else(|| self.workspace_root.get().cloned())
            .ok_or_else(|| Error::invalid_params("no project root: pass `root`".to_owned()))?;
        if let Some(repo) = self.discover_and_store(hint.clone()).await {
            return Ok(repo);
        }
        // Discovery published its findings; say why it found no repo.
        match tokio::task::spawn_blocking(move || LidRepo::discover(&hint)).await {
            Ok(Ok(repo)) => Ok(Arc::new(repo)),
            Ok(Err(e)) => Err(navigator::load_error(&e)),
            Err(e) => Err(internal(format!("repo discovery task failed: {e}"))),
        }
    }

    /// Run one Navigator command: parse, edit on a blocking thread under
    /// the edit lock, reload so diagnostics and `lid/graphChanged` follow,
    /// and answer with the edit's message.
    ///
    /// The edit validates against the disk, not the cached snapshot, which
    /// a superseded reload can leave behind a previous edit. Run it in a
    /// spawned task: a cancelled request must not skip the reload.
    async fn run_navigator_command(
        self: Arc<Self>,
        name: String,
        argument: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let command = Command::parse(&name, argument)?;
        let _editing = self.edit_lock.lock().await;
        let hint = self
            .repo_root
            .get()
            .or_else(|| self.workspace_root.get())
            .cloned()
            .ok_or_else(|| Error::invalid_params("no project root".to_owned()))?;
        let message = tokio::task::spawn_blocking(move || {
            let repo = LidRepo::discover(&hint).map_err(|e| navigator::load_error(&e))?;
            command.run(&repo).map_err(|e| navigator::edit_error(&e))
        })
        .await
        .map_err(|e| internal(format!("edit task failed: {e}")))??;
        // Until the edit is in the cached snapshot, the next request would
        // validate against a stale one: retry past superseding reloads.
        let reload = loop {
            let generation = self.reload_gen.fetch_add(1, Ordering::SeqCst) + 1;
            let reload = self.reload_now(generation).await;
            if reload != Reload::Superseded {
                break reload;
            }
        };
        if reload == Reload::Panicked {
            // The edit is on disk, so an error would misreport it; the cached
            // snapshot is behind it. Have the client read the graph again: it
            // gets the load error until the next reload succeeds.
            self.send_graph_changed().await;
            return Ok(serde_json::json!({
                "message": message,
                "warning": RELOAD_FAILED_WARNING,
            }));
        }
        Ok(serde_json::json!({ "message": message }))
    }

    // ── Diagnostics ────────────────────────────────────────────────────────────

    /// The URI of `path` as the client spells it: rebased onto the client's
    /// workspace root when it lies under the resolved one.
    fn client_uri(&self, path: &Path) -> Option<Url> {
        let path = match self.client_root.get() {
            Some((resolved, spelled)) => path
                .strip_prefix(resolved)
                .map_or_else(|_| path.to_path_buf(), |rest| spelled.join(rest)),
            None => path.to_path_buf(),
        };
        Url::from_file_path(path).ok()
    }

    /// The stored workspace diagnostics for the file behind `uri`.
    async fn workspace_entries(&self, uri: &Url) -> Vec<WorkspaceDiagnostic> {
        let Some(path) = canonical_path(uri) else {
            return Vec::new();
        };
        self.workspace_diags
            .read()
            .await
            .get(&path)
            .cloned()
            .unwrap_or_default()
    }

    /// Compute and publish diagnostics for the open buffer `uri` from its
    /// latest text in the store. No-ops when no LID repo is loaded or the
    /// buffer was closed meanwhile.
    async fn publish_diagnostics_for(&self, uri: Url) {
        // Before the lock: a first discovery publishes the workspace itself.
        if self.get_repo(&uri).await.is_none() {
            return;
        }
        let _publishing = self.publish_lock.lock().await;
        // Read again under the lock: a reload that held it meanwhile may
        // have replaced or dropped the repo and published from that.
        let Some(repo) = self.repo.read().await.clone() else {
            return;
        };
        let Some(doc) = self.store.get(uri.as_str()) else {
            return;
        };
        let buffer = buffer_diagnostics_async(&repo, &uri, &doc.text).await;
        let path = canonical_path(&uri);
        let live = if path.as_deref().is_some_and(|p| affects_staleness(&repo, p)) {
            self.refresh_live(&repo, path.as_deref()).await
        } else {
            self.live_staleness.read().await.clone()
        };
        let workspace = with_live(
            &self.workspace_entries(&uri).await,
            path.as_ref().and_then(|p| live.get(p)),
        );
        self.client
            .publish_diagnostics(uri, wsd::merge(&workspace, Some(buffer)), Some(doc.version))
            .await;
    }

    /// Recompute the live staleness from the open buffers and republish
    /// every file but `skip` whose live staleness changed: an edit in one
    /// file can make a stamped spec in another stale, or fresh again. The
    /// caller holds `publish_lock`.
    async fn refresh_live(&self, repo: &Arc<LidRepo>, skip: Option<&Path>) -> WorkspaceMap {
        let live = self.current_live(repo).await;
        let old = std::mem::replace(&mut *self.live_staleness.write().await, live.clone());
        let changed: BTreeSet<&PathBuf> = old
            .keys()
            .chain(live.keys())
            .filter(|p| old.get(*p) != live.get(*p) && Some(p.as_path()) != skip)
            .collect();
        for p in changed {
            self.publish_path(repo, p, live.get(p)).await;
        }
        live
    }

    /// The live staleness of `repo` and the open buffers; none while the
    /// project fails to load, whose one `load` error replaces every finding.
    async fn current_live(&self, repo: &Arc<LidRepo>) -> WorkspaceMap {
        if self.last_load_error.lock().await.is_some() {
            return WorkspaceMap::new();
        }
        let repo = Arc::clone(repo);
        let docs = self.store.snapshot_all();
        match tokio::task::spawn_blocking(move || live_staleness(&repo, &docs)).await {
            Ok(live) => live,
            Err(e) => {
                tracing::error!(error = %e, "live staleness task failed — showing none");
                WorkspaceMap::new()
            }
        }
    }

    /// Publish the file at `path` with its stored workspace diagnostics, its
    /// `live` staleness and, when it is open, its buffer diagnostics.
    async fn publish_path(
        &self,
        repo: &Arc<LidRepo>,
        path: &Path,
        live: Option<&Vec<WorkspaceDiagnostic>>,
    ) {
        let Some(uri) = self.client_uri(path) else {
            return;
        };
        let stored = self
            .workspace_diags
            .read()
            .await
            .get(path)
            .cloned()
            .unwrap_or_default();
        let workspace = with_live(&stored, live);
        let open = self.store.snapshot_all().into_iter().find(|d| {
            Url::parse(&d.uri)
                .ok()
                .as_ref()
                .and_then(canonical_path)
                .as_deref()
                == Some(path)
        });
        match open {
            Some(doc) => {
                let uri = Url::parse(&doc.uri).unwrap_or(uri);
                let buffer = buffer_diagnostics_async(repo, &uri, &doc.text).await;
                self.client
                    .publish_diagnostics(
                        uri,
                        wsd::merge(&workspace, Some(buffer)),
                        Some(doc.version),
                    )
                    .await;
            }
            None => {
                self.client
                    .publish_diagnostics(uri, wsd::merge(&workspace, None), None)
                    .await;
            }
        }
    }

    /// Store `map` as the workspace diagnostics and publish every file
    /// whose diagnostics may have changed: each file in the old or new map,
    /// and each open buffer (whose buffer diagnostics follow the repo). With
    /// `only_if_changed`, nothing is published when `map` is the stored one.
    /// Then send `summary` as `lid/checkSummary`, after the diagnostics.
    /// The caller holds `publish_lock`, so a publish is ordered with the
    /// generation check and the store that produced it.
    async fn publish_workspace_locked(
        &self,
        map: WorkspaceMap,
        only_if_changed: bool,
        summary: CheckSummaryParams,
    ) {
        let old = {
            let mut stored = self.workspace_diags.write().await;
            if only_if_changed && *stored == map {
                drop(stored);
                // A first discovery of a clean repo stores the empty map it
                // started with: the summary is still news.
                self.send_summary(summary).await;
                return;
            }
            std::mem::replace(&mut *stored, map.clone())
        };
        let repo = self.repo.read().await.clone();
        let live = match repo.as_ref() {
            Some(r) => self.current_live(r).await,
            None => WorkspaceMap::new(),
        };
        let old_live = std::mem::replace(&mut *self.live_staleness.write().await, live.clone());
        let mut published = BTreeSet::new();
        for doc in self.store.snapshot_all() {
            let Ok(uri) = Url::parse(&doc.uri) else {
                continue;
            };
            let path = canonical_path(&uri);
            let workspace = with_live(
                path.as_ref()
                    .and_then(|p| map.get(p))
                    .map_or(&[][..], Vec::as_slice),
                path.as_ref().and_then(|p| live.get(p)),
            );
            let buffer = match repo.as_ref() {
                Some(r) => Some(buffer_diagnostics_async(r, &uri, &doc.text).await),
                None => None,
            };
            self.client
                .publish_diagnostics(uri, wsd::merge(&workspace, buffer), Some(doc.version))
                .await;
            published.extend(path);
        }
        for path in old
            .keys()
            .chain(map.keys())
            .chain(old_live.keys())
            .chain(live.keys())
        {
            if !published.insert(path.clone()) {
                continue;
            }
            let Some(uri) = self.client_uri(path) else {
                continue;
            };
            let workspace = with_live(map.get(path).map_or(&[][..], Vec::as_slice), live.get(path));
            self.client
                .publish_diagnostics(uri, wsd::merge(&workspace, None), None)
                .await;
        }
        self.send_summary(summary).await;
    }

    /// The `lid/checkSummary` of `map`, with files under the client's URIs.
    fn summarize(&self, map: &WorkspaceMap) -> CheckSummaryParams {
        check_summary::summarize(map, |p| self.client_uri(p))
    }

    /// Send `summary` as `lid/checkSummary` if the client asked for it and
    /// it differs from the last one sent.
    async fn send_summary(&self, summary: CheckSummaryParams) {
        if !self.check_summary.load(Ordering::Relaxed) {
            return;
        }
        let mut last = self.last_summary.lock().await;
        if last.as_ref() == Some(&summary) {
            return;
        }
        *last = Some(summary.clone());
        self.client.send_notification::<CheckSummary>(summary).await;
    }
}

impl State {
    /// Ask the client to re-request code lenses after a reload: citation
    /// counts in an open spec file change when other files do. Spawned,
    /// because awaiting a server-to-client request inside a handler blocks
    /// the dispatch loop that would deliver its response.
    fn refresh_code_lenses(&self) {
        if !self.code_lens_refresh.load(Ordering::Relaxed) {
            return;
        }
        let client = self.client.clone();
        tokio::spawn(async move {
            if let Err(e) = client.code_lens_refresh().await {
                tracing::warn!(error = %e, "code lens refresh failed");
            }
        });
    }
}

impl LidServer {
    /// `lid/graph`: the project as the Navigator draws it.
    pub(crate) async fn graph(&self, params: GraphParams) -> Result<lid_core::navigator::Graph> {
        if let Some(message) = self.last_load_error.lock().await.clone() {
            return Err(internal(message));
        }
        let repo = self.navigator_repo(params.root.as_ref()).await?;
        Ok(lid_core::navigator::build_graph(&repo))
    }
}

fn internal(message: String) -> Error {
    let mut e = Error::internal_error();
    e.message = message.into();
    e
}

#[tower_lsp::async_trait]
impl LanguageServer for LidServer {
    async fn initialize(&self, params: InitializeParams) -> Result<InitializeResult> {
        #[allow(deprecated)] // `root_uri` is the fallback for clients without folders
        let root = params
            .workspace_folders
            .as_ref()
            .and_then(|f| f.first())
            .and_then(|f| f.uri.to_file_path().ok())
            .or_else(|| params.root_uri.as_ref().and_then(|u| u.to_file_path().ok()));
        if let Some(root) = root {
            if let Ok(resolved) = std::fs::canonicalize(&root) {
                let _ = self.client_root.set((resolved, root.clone()));
            }
            let _ = self.workspace_root.set(root);
        }
        let snippets = params
            .capabilities
            .text_document
            .and_then(|t| t.completion)
            .and_then(|c| c.completion_item)
            .and_then(|i| i.snippet_support)
            .unwrap_or(false);
        self.snippet_support.store(snippets, Ordering::Relaxed);
        let relative_patterns = params
            .capabilities
            .workspace
            .as_ref()
            .and_then(|w| w.did_change_watched_files.as_ref())
            .and_then(|w| w.relative_pattern_support)
            .unwrap_or(false);
        self.relative_pattern_support
            .store(relative_patterns, Ordering::Relaxed);
        let lens_refresh = params
            .capabilities
            .workspace
            .as_ref()
            .and_then(|w| w.code_lens.as_ref())
            .and_then(|c| c.refresh_support)
            .unwrap_or(false);
        self.code_lens_refresh
            .store(lens_refresh, Ordering::Relaxed);
        let summary = params
            .initialization_options
            .as_ref()
            .and_then(|o| o.get("checkSummary"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        self.check_summary.store(summary, Ordering::Relaxed);
        let capabilities = ServerCapabilities {
            text_document_sync: Some(TextDocumentSyncCapability::Kind(TextDocumentSyncKind::FULL)),
            hover_provider: Some(HoverProviderCapability::Simple(true)),
            definition_provider: Some(OneOf::Left(true)),
            references_provider: Some(OneOf::Left(true)),
            workspace_symbol_provider: Some(OneOf::Left(true)),
            rename_provider: Some(OneOf::Right(RenameOptions {
                prepare_provider: Some(true),
                work_done_progress_options: WorkDoneProgressOptions::default(),
            })),
            completion_provider: Some(CompletionOptions {
                // `*` ends the `**` that opens a new spec line's ID.
                trigger_characters: Some(vec![" ".into(), ",".into(), "*".into()]),
                ..CompletionOptions::default()
            }),
            code_action_provider: Some(CodeActionProviderCapability::Options(CodeActionOptions {
                code_action_kinds: Some(vec![CodeActionKind::QUICKFIX]),
                ..CodeActionOptions::default()
            })),
            semantic_tokens_provider: Some(
                SemanticTokensServerCapabilities::SemanticTokensOptions(SemanticTokensOptions {
                    legend: handlers::semantic_tokens::legend(),
                    full: Some(SemanticTokensFullOptions::Bool(true)),
                    range: Some(true),
                    ..SemanticTokensOptions::default()
                }),
            ),
            document_link_provider: Some(DocumentLinkOptions {
                resolve_provider: Some(false),
                work_done_progress_options: WorkDoneProgressOptions::default(),
            }),
            document_symbol_provider: Some(OneOf::Left(true)),
            code_lens_provider: Some(CodeLensOptions {
                resolve_provider: Some(false),
            }),
            execute_command_provider: Some(ExecuteCommandOptions {
                commands: COMMANDS.iter().map(|c| (*c).to_owned()).collect(),
                work_done_progress_options: WorkDoneProgressOptions::default(),
            }),
            experimental: Some(serde_json::json!({
                "lidNavigator": { "version": PROTOCOL_VERSION }
            })),
            ..ServerCapabilities::default()
        };

        Ok(InitializeResult {
            server_info: Some(ServerInfo {
                name: env!("CARGO_PKG_NAME").to_owned(),
                version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            }),
            capabilities,
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        // Load the repo now, so the problem list fills before any file is
        // opened. A request may already have loaded it.
        if let Some(root) = self.workspace_root.get().cloned()
            && self.repo.read().await.is_none()
        {
            self.discover_and_store(root).await;
        }

        tracing::info!("client connected, server is ready");

        // Spawn all client calls in a background task so the handler
        // returns immediately. `register_capability` sends a server→client
        // REQUEST and then awaits the response on stdin. Awaiting it inline
        // in the tower-lsp dispatch loop deadlocks: the loop can't process
        // the response because it's blocked waiting for the handler to return.
        let client = self.client.clone();
        tokio::spawn(async move {
            client
                .log_message(
                    MessageType::INFO,
                    format!("lid-lsp {} ready", env!("CARGO_PKG_VERSION")),
                )
                .await;

            let watchers = watcher_globs()
                .into_iter()
                .map(|glob| FileSystemWatcher {
                    glob_pattern: GlobPattern::String(glob),
                    kind: None,
                })
                .collect::<Vec<_>>();

            let opts = DidChangeWatchedFilesRegistrationOptions { watchers };
            if let Ok(opts_value) = serde_json::to_value(opts) {
                let reg = Registration {
                    id: "lid-file-watcher".to_owned(),
                    method: "workspace/didChangeWatchedFiles".to_owned(),
                    register_options: Some(opts_value),
                };
                if let Err(e) = client.register_capability(vec![reg]).await {
                    tracing::warn!(error = %e, "could not register file watchers");
                }
            }
        });
    }

    // ── Text document lifecycle ─────────────────────────────────────────────

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let td = params.text_document;
        let uri = td.uri.clone();
        let version = td.version;
        let text = td.text;
        tracing::debug!(uri = %uri, version, "did_open");
        let _ = self.store.upsert(uri.as_str().to_owned(), text, version);
        self.publish_diagnostics_for(uri).await;
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let uri = params.text_document.uri.clone();
        let version = params.text_document.version;
        let Some(change) = params.content_changes.into_iter().next() else {
            tracing::warn!(uri = %uri, "did_change with no content");
            return;
        };
        let text = change.text;
        tracing::debug!(uri = %uri, version, "did_change");
        let _ = self.store.upsert(uri.as_str().to_owned(), text, version);
        // Publish diagnostics against the *current* repo without reloading —
        // the user may be mid-keystroke and the on-disk state is stale.
        self.publish_diagnostics_for(uri).await;
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let uri = params.text_document.uri.clone();
        tracing::debug!(uri = %uri, "did_close");
        let _ = self.store.remove(uri.as_str());
        // Back to the saved file's workspace findings, the buffer-owned
        // checks included.
        let _publishing = self.publish_lock.lock().await;
        let path = canonical_path(&uri);
        let repo = self.repo.read().await.clone();
        let live = match &repo {
            Some(r) => self.refresh_live(r, path.as_deref()).await,
            None => WorkspaceMap::new(),
        };
        let workspace = with_live(
            &self.workspace_entries(&uri).await,
            path.as_ref().and_then(|p| live.get(p)),
        );
        self.client
            .publish_diagnostics(uri, wsd::merge(&workspace, None), None)
            .await;
    }

    /// On save: reload the repo from disk (debounced) so changes to spec
    /// files, the index or source `@spec` annotations are picked up.
    async fn did_save(&self, params: DidSaveTextDocumentParams) {
        let uri = params.text_document.uri;
        tracing::debug!(uri = %uri, "did_save");
        self.schedule_reload();
    }

    /// External file change (AI agent, git, script). Reload the repo
    /// (debounced) and republish diagnostics, so they stay accurate without
    /// the user touching anything.
    async fn did_change_watched_files(&self, params: DidChangeWatchedFilesParams) {
        let paths: Vec<_> = params
            .changes
            .iter()
            .filter_map(|e| e.uri.to_file_path().ok())
            .collect();
        tracing::debug!(?paths, "did_change_watched_files");
        // JSON and code are watched everywhere, so build output and
        // dependencies (`target/`, `node_modules/`) send events for files
        // no load reads.
        if let Some(repo) = self.repo.read().await.clone() {
            let uris: Vec<Url> = params.changes.into_iter().map(|e| e.uri).collect();
            let unread = tokio::task::spawn_blocking(move || {
                !uris.is_empty() && uris.iter().all(|uri| is_unread(&repo, uri))
            })
            .await;
            if unread.unwrap_or(false) {
                return;
            }
        }
        self.schedule_reload();
    }

    async fn execute_command(
        &self,
        params: ExecuteCommandParams,
    ) -> Result<Option<serde_json::Value>> {
        let argument = params
            .arguments
            .into_iter()
            .next()
            .ok_or_else(|| Error::invalid_params("expected one object argument".to_owned()))?;
        let state = Arc::clone(&self.state);
        tokio::spawn(state.run_navigator_command(params.command, argument))
            .await
            .map_err(|e| internal(format!("command task failed: {e}")))?
            .map(Some)
    }

    // ── Feature handlers ────────────────────────────────────────────────────

    async fn hover(&self, params: HoverParams) -> Result<Option<Hover>> {
        let uri = params.text_document_position_params.text_document.uri;
        let position = params.text_document_position_params.position;
        let Some(doc) = self.store.get(uri.as_str()) else {
            return Ok(None);
        };
        let Some(repo) = self.get_repo(&uri).await else {
            return Ok(None);
        };
        if is_index_buffer(&uri)
            && let Some(h) = handlers::segment::hover_in_index(&repo, &doc.text, position)
        {
            return Ok(Some(h));
        }
        Ok(handlers::hover::hover_at_position(
            &repo,
            Path::new(uri.path()),
            &doc.text,
            position,
        ))
    }

    async fn completion(&self, params: CompletionParams) -> Result<Option<CompletionResponse>> {
        let uri = params.text_document_position.text_document.uri;
        let position = params.text_document_position.position;
        let Some(doc) = self.store.get(uri.as_str()) else {
            return Ok(None);
        };
        let Some(repo) = self.get_repo(&uri).await else {
            return Ok(None);
        };
        Ok(handlers::completion::completions_at_position(
            &repo,
            uri.as_str(),
            &doc.text,
            position,
            self.snippet_support.load(Ordering::Relaxed),
        ))
    }

    async fn code_action(&self, params: CodeActionParams) -> Result<Option<CodeActionResponse>> {
        let uri = params.text_document.uri;
        let Some(doc) = self.store.get(uri.as_str()) else {
            return Ok(None);
        };
        let Some(repo) = self.get_repo(&uri).await else {
            return Ok(None);
        };
        let diagnostics = params.context.diagnostics;
        let actions = self
            .blocking(move |state| {
                handlers::code_action::code_actions(
                    &repo,
                    &state.store,
                    &uri,
                    &doc.text,
                    &diagnostics,
                )
            })
            .await?;
        Ok(Some(actions))
    }

    /// Tokens depend only on the text, so no repo is needed: highlighting
    /// keeps working while `index.yaml` fails to parse.
    async fn semantic_tokens_full(
        &self,
        params: SemanticTokensParams,
    ) -> Result<Option<SemanticTokensResult>> {
        let uri = params.text_document.uri;
        let Some(doc) = self.store.get(uri.as_str()) else {
            return Ok(None);
        };
        let tokens =
            handlers::semantic_tokens::full(Path::new(uri.path()), &doc.text, is_spec_buffer(&uri));
        Ok(Some(SemanticTokensResult::Tokens(tokens)))
    }

    async fn semantic_tokens_range(
        &self,
        params: SemanticTokensRangeParams,
    ) -> Result<Option<SemanticTokensRangeResult>> {
        let uri = params.text_document.uri;
        let Some(doc) = self.store.get(uri.as_str()) else {
            return Ok(None);
        };
        let tokens = handlers::semantic_tokens::range(
            Path::new(uri.path()),
            &doc.text,
            is_spec_buffer(&uri),
            params.range,
        );
        Ok(Some(SemanticTokensRangeResult::Tokens(tokens)))
    }

    async fn document_link(&self, params: DocumentLinkParams) -> Result<Option<Vec<DocumentLink>>> {
        let uri = params.text_document.uri;
        let index = is_index_buffer(&uri);
        if !index && !is_arrow_doc_buffer(&uri) {
            return Ok(None);
        }
        let Some(doc) = self.store.get(uri.as_str()) else {
            return Ok(None);
        };
        let Some(repo) = self.get_repo(&uri).await else {
            return Ok(None);
        };
        Ok(Some(if index {
            handlers::document_link::links_for_index(&repo, &doc.text)
        } else {
            handlers::document_link::links_for_arrow_doc(&repo, &doc.text)
        }))
    }

    /// `None` rather than an empty outline for other buffers, so editors do
    /// not show an empty group next to their own Markdown outline.
    async fn document_symbol(
        &self,
        params: DocumentSymbolParams,
    ) -> Result<Option<DocumentSymbolResponse>> {
        let uri = params.text_document.uri;
        let Some(doc) = self.store.get(uri.as_str()) else {
            return Ok(None);
        };
        let symbols = if is_spec_buffer(&uri) {
            handlers::document_symbol::symbols_for_spec_buffer(&doc.text)
        } else if is_index_buffer(&uri) {
            handlers::document_symbol::symbols_for_index(&doc.text)
        } else {
            return Ok(None);
        };
        Ok(Some(DocumentSymbolResponse::Nested(symbols)))
    }

    async fn code_lens(&self, params: CodeLensParams) -> Result<Option<Vec<CodeLens>>> {
        let uri = params.text_document.uri;
        if !is_spec_buffer(&uri) {
            return Ok(None);
        }
        let Some(doc) = self.store.get(uri.as_str()) else {
            return Ok(None);
        };
        let Some(repo) = self.get_repo(&uri).await else {
            return Ok(None);
        };
        Ok(Some(handlers::code_lens::code_lenses(
            &repo, &uri, &doc.text,
        )))
    }

    async fn goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> Result<Option<GotoDefinitionResponse>> {
        let uri = params.text_document_position_params.text_document.uri;
        let position = params.text_document_position_params.position;
        let Some(doc) = self.store.get(uri.as_str()) else {
            return Ok(None);
        };
        if is_index_buffer(&uri)
            && let Some(loc) = handlers::segment::definition_in_index(&uri, &doc.text, position)
        {
            return Ok(Some(GotoDefinitionResponse::Scalar(loc)));
        }
        let Some(repo) = self.get_repo(&uri).await else {
            return Ok(None);
        };
        Ok(handlers::definition::definition_at_position(
            &repo,
            Path::new(uri.path()),
            &doc.text,
            position,
        ))
    }

    async fn references(&self, params: ReferenceParams) -> Result<Option<Vec<Location>>> {
        let uri = params.text_document_position.text_document.uri;
        let position = params.text_document_position.position;
        let include_declaration = params.context.include_declaration;
        let Some(doc) = self.store.get(uri.as_str()) else {
            return Ok(None);
        };
        if is_index_buffer(&uri)
            && let Some(locs) = handlers::segment::references_in_index(
                &uri,
                &doc.text,
                position,
                include_declaration,
            )
        {
            return Ok(Some(locs));
        }
        let Some(repo) = self.get_repo(&uri).await else {
            return Ok(None);
        };
        self.blocking(move |state| {
            handlers::references::references_at_position(
                &repo,
                &state.store,
                Path::new(uri.path()),
                &doc.text,
                position,
                include_declaration,
            )
        })
        .await
    }

    async fn prepare_rename(
        &self,
        params: TextDocumentPositionParams,
    ) -> Result<Option<PrepareRenameResponse>> {
        let uri = params.text_document.uri;
        let position = params.position;
        let Some(doc) = self.store.get(uri.as_str()) else {
            return Ok(None);
        };
        Ok(handlers::rename::prepare_rename_at_position(
            Path::new(uri.path()),
            &doc.text,
            position,
        ))
    }

    async fn rename(&self, params: RenameParams) -> Result<Option<WorkspaceEdit>> {
        let uri = params.text_document_position.text_document.uri;
        let position = params.text_document_position.position;
        let new_name = params.new_name;
        let Some(doc) = self.store.get(uri.as_str()) else {
            return Ok(None);
        };
        let Some(repo) = self.get_repo(&uri).await else {
            return Ok(None);
        };
        let renamed = self
            .blocking(move |state| {
                handlers::rename::rename_at_position(
                    &repo,
                    &state.store,
                    Path::new(uri.path()),
                    &doc.text,
                    position,
                    &new_name,
                )
                .map_err(|e| e.to_string())
            })
            .await?;
        match renamed {
            Ok(edit) => Ok(Some(edit)),
            Err(e) => Err(tower_lsp::jsonrpc::Error::invalid_params(e)),
        }
    }

    async fn symbol(
        &self,
        params: WorkspaceSymbolParams,
    ) -> Result<Option<Vec<SymbolInformation>>> {
        let Some(repo) = self.repo.read().await.clone() else {
            return Ok(None);
        };
        Ok(Some(handlers::workspace_symbol::list_symbols(
            &repo,
            &params.query,
        )))
    }

    async fn shutdown(&self) -> Result<()> {
        tracing::info!("shutdown requested");
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn url(path: &str) -> Url {
        Url::parse(&format!("file://{path}")).unwrap()
    }

    #[test]
    fn settings_key_line_finds_the_key_under_a_commented_or_quoted_settings() {
        assert_eq!(
            settings_key_line("a: 1\nsettings:\n  baseline: x.json\n", "baseline"),
            Some(3)
        );
        assert_eq!(
            settings_key_line(
                "a: 1\nsettings:  # project\n  baseline: x.json\n",
                "baseline"
            ),
            Some(3),
            "trailing comment"
        );
        assert_eq!(
            settings_key_line("a: 1\n\"settings\":\n  \"baseline\": x.json\n", "baseline"),
            Some(3),
            "quoted"
        );
        assert_eq!(
            settings_key_line("a: 1\n'settings':\n  'baseline': x.json\n", "baseline"),
            Some(3),
            "single-quoted"
        );
        assert_eq!(
            settings_key_line("a: 1\nsettings: {baseline: x.json}\n", "baseline"),
            Some(2),
            "flow style falls back to the settings line"
        );
        assert_eq!(
            settings_key_line("a: 1\nother:\n  baseline: x.json\n", "baseline"),
            None,
            "baseline under another block"
        );
        let text = "a: 1\nsettings:\n  baseline: x.json\n  results: [r/*.xml]\n  base: main\n";
        assert_eq!(settings_key_line(text, "results"), Some(4));
        assert_eq!(settings_key_line(text, "base"), Some(5));
        assert_eq!(
            settings_key_line("a: 1\nsettings: {results: [r/*.xml]}\n", "results"),
            Some(2),
            "flow style falls back to the settings line"
        );
    }

    #[test]
    fn every_file_lid_core_reads_a_citation_from_is_watched() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let files = [
            ("docs/arrows/index.yaml", "schema_version: 2\narrows: {}\n"),
            (
                "docs/arrows/auth.md",
                "# Arrow: auth\n\n## References\n\n### Tests\n- `scenarios/`\n\n### Code\n- `tools/gen`\n",
            ),
            ("docs/arrows/stamps.yaml", "# @spec NOPE-001\n"),
            ("scenarios/a.yaml", "# @spec NOPE-002\n"),
            ("tools/gen", "# @spec NOPE-003\n"),
            ("tests/data.txt", "@spec NOPE-004\n"),
            ("tests/features/login.feature", "# @spec NOPE-005\n"),
            ("test/fixture.cfg", "# @spec NOPE-006\n"),
            ("evals/c/case.yaml", "# @spec NOPE-007\n"),
            ("src/a.kt", "// @spec NOPE-008\n"),
            ("src/login.spec.snap", "@spec NOPE-009\n"),
            ("x.json", "{\"spec_ids\": [\"NOPE-010\"]}\n"),
        ];
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let repo = LidRepo::discover(root).unwrap();
        let mut globs = globset::GlobSetBuilder::new();
        for glob in watcher_globs()
            .into_iter()
            .chain(evidence_globs(&repo, None).iter().map(WatchGlob::plain))
        {
            globs.add(globset::Glob::new(&glob).unwrap());
        }
        let globs = globs.build().unwrap();
        let cited: std::collections::BTreeSet<&Path> = repo
            .citations
            .iter()
            .map(|c| c.file.strip_prefix(&repo.root).unwrap_or(&c.file))
            .collect();
        // Every fixture but the index and the arrow doc cites a spec.
        assert_eq!(cited.len(), files.len() - 2, "{cited:?}");
        let unwatched: Vec<_> = cited.iter().filter(|p| !globs.is_match(p)).collect();
        assert!(
            unwatched.is_empty(),
            "unwatched citation files: {unwatched:?}"
        );
    }

    #[test]
    fn a_declared_path_with_glob_metacharacters_is_watched_literally() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let doc = "# Arrow: app\n\n## References\n\n### Tests\n- `app/[slug]/`\n- `w*ld?/`\n\n### Code\n- `{a,b}/x]y`\n";
        for (path, text) in [
            ("docs/arrows/index.yaml", "schema_version: 2\narrows: {}\n"),
            ("docs/arrows/app.md", doc),
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let repo = LidRepo::discover(root).unwrap();
        let mut globs = globset::GlobSetBuilder::new();
        for glob in evidence_globs(&repo, None) {
            globs.add(globset::Glob::new(&glob.plain()).unwrap());
        }
        let globs = globs.build().unwrap();
        for literal in [
            "app/[slug]/page.feature",
            "w*ld?/case.txt",
            "{a,b}/x]y",
            "{a,b}/x]y/gen.txt",
        ] {
            assert!(globs.is_match(literal), "{literal} is not watched");
        }
        for other in ["app/s/page.feature", "world/case.txt", "a/x]y"] {
            assert!(!globs.is_match(other), "{other} matched a declared path");
        }
    }

    /// What [`load`] makes of the project at `root`.
    #[allow(clippy::panic)]
    fn loaded(root: &Path) -> (Box<LidRepo>, WorkspaceMap) {
        let cache = StdMutex::new(BaseCache::default());
        let Load::Loaded(repo, map, _) = load(root, &cache) else {
            panic!("the project did not load");
        };
        (repo, map)
    }

    /// The `schema` diagnostics `load` publishes on `index.yaml` of the
    /// project at `root`, as (0-based line, severity, message), in line
    /// order.
    fn index_schema_diagnostics(
        root: &Path,
    ) -> Vec<(
        u32,
        Option<tower_lsp::lsp_types::DiagnosticSeverity>,
        String,
    )> {
        let (repo, map) = loaded(root);
        let mut diags: Vec<_> = map
            .get(&repo.root.join("docs/arrows/index.yaml"))
            .into_iter()
            .flatten()
            .filter(|d| d.check == Some(CheckId::Schema))
            .map(|d| {
                let d = &d.diagnostic;
                (d.range.start.line, d.severity, d.message.clone())
            })
            .collect();
        diags.sort();
        diags
    }

    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    #[test]
    fn load_reports_unapplied_results_and_base_on_their_lines() {
        let dir = project(&[(
            "docs/arrows/index.yaml",
            "schema_version: 2\narrows: {}\nsettings:\n  results: [missing/*.xml]\n  base: no-such-branch\n",
        )]);
        let diags = index_schema_diagnostics(dir.path());
        let error = Some(tower_lsp::lsp_types::DiagnosticSeverity::ERROR);
        assert_eq!(diags.len(), 2, "{diags:?}");
        let (line, severity, message) = &diags[0];
        assert_eq!((*line, *severity), (3, error), "{diags:?}");
        assert!(
            message.starts_with(
                "settings.results: no file matches the results pattern `missing/*.xml`; not applied, so its proven-coverage findings are not shown"
            ),
            "{message}"
        );
        let (line, severity, message) = &diags[1];
        assert_eq!((*line, *severity), (4, error), "{diags:?}");
        assert!(
            message.starts_with("settings.base no-such-branch: "),
            "{message}"
        );
        assert!(
            message.contains("not applied, so its lost-links findings are not shown"),
            "{message}"
        );
    }

    #[test]
    fn unapplied_results_in_a_flow_mapping_are_reported_on_the_settings_line() {
        let dir = project(&[(
            "docs/arrows/index.yaml",
            "schema_version: 2\narrows: {}\nsettings: {results: [missing/*.xml]}\n",
        )]);
        let diags = index_schema_diagnostics(dir.path());
        assert_eq!(diags.len(), 1, "{diags:?}");
        assert_eq!(diags[0].0, 2, "{diags:?}");
        assert!(diags[0].2.starts_with("settings.results: "), "{diags:?}");
    }

    #[cfg(unix)]
    #[test]
    fn results_that_lead_outside_the_project_are_reported_on_their_line() {
        let outside = tempfile::tempdir().unwrap();
        let report = outside.path().join("report.xml");
        std::fs::write(&report, "<testsuite><testcase name=\"a\"/></testsuite>\n").unwrap();
        let dir = project(&[(
            "docs/arrows/index.yaml",
            "schema_version: 2\narrows: {}\nsettings:\n  fail_on: error\n  results: [r/*.xml]\n",
        )]);
        std::fs::create_dir_all(dir.path().join("r")).unwrap();
        std::os::unix::fs::symlink(&report, dir.path().join("r/a.xml")).unwrap();
        let diags = index_schema_diagnostics(dir.path());
        assert_eq!(diags.len(), 1, "{diags:?}");
        assert_eq!(diags[0].0, 4, "{diags:?}");
        assert!(
            diags[0]
                .2
                .starts_with("settings.results: r/a.xml leads outside the project"),
            "{diags:?}"
        );
    }

    #[test]
    fn a_baseline_cannot_hide_unapplied_results() {
        // The baseline records every finding, the unapplied results among
        // them.
        let index = "schema_version: 2\narrows: {}\nsettings:\n  results: [missing/*.xml]\n  baseline: lid-baseline.json\n";
        let dir = project(&[
            ("docs/arrows/index.yaml", index),
            ("tests/orphan.rs", "// @spec NOPE-001\n"),
        ]);
        let repo = LidRepo::discover(dir.path()).unwrap();
        let mut findings = lid_core::settings::run_checks(&repo, None);
        assert!(!findings.is_empty(), "the baseline would record nothing");
        let message = "settings.results: no file matches the results pattern `missing/*.xml`; not applied, so its proven-coverage findings are not shown; `lidc check` fails on this";
        findings.push(Finding {
            check: CheckId::Schema,
            severity: lid_core::checks::Severity::Error,
            category: lid_core::checks::Category::Schema,
            message: message.to_owned(),
            location: Some(lid_core::checks::Location {
                path: repo.root.join("docs/arrows/index.yaml"),
                line: Some(4),
            }),
            spec: None,
            remediation: None,
            related: Vec::new(),
        });
        let baseline = lid_core::baseline::Baseline::from_findings(&findings, &repo.root);
        std::fs::write(
            dir.path().join("lid-baseline.json"),
            baseline.to_json().unwrap(),
        )
        .unwrap();
        let (_, map) = loaded(dir.path());
        let shown: Vec<_> = map.values().flatten().collect();
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].check, Some(CheckId::Schema), "{shown:?}");
        assert_eq!(shown[0].diagnostic.range.start.line, 3, "{shown:?}");
        // The baseline records this very finding, so it does match.
        assert!(
            shown[0].diagnostic.message.starts_with(message),
            "{shown:?}"
        );
    }

    #[test]
    fn settings_results_with_glob_metacharacters_are_watched_literally() {
        // `lid-core` reads a path with none of `*?[{` as one file, and in a
        // pattern the components before the first with one literally.
        let (_dir, repo) = repo_with_settings(
            "settings:\n  results: ['p}q/*.xml', './x}y.xml', 'r/./[ab].xml']\n",
        );
        let mut globs = globset::GlobSetBuilder::new();
        for glob in evidence_globs(&repo, None) {
            globs.add(globset::Glob::new(&glob.plain()).unwrap());
        }
        let globs = globs.build().unwrap();
        for watched in ["p}q/t.xml", "x}y.xml", "r/a.xml", "r/b.xml"] {
            assert!(globs.is_match(watched), "{watched} is not watched");
        }
        for other in ["pq/t.xml", "p}q/t.json", "r/c.xml"] {
            assert!(!globs.is_match(other), "{other} is watched");
        }
    }

    // Unix paths.
    #[cfg(unix)]
    #[test]
    fn base_refs_under_a_directory_with_glob_metacharacters_are_watched_literally() {
        let (_dir, repo) = repo_with_settings("settings:\n  base: main\n");
        let git = GitDirs {
            git_dir: PathBuf::from("/w[1]/{a}/.git"),
            common_dir: PathBuf::from("/w[1]/{a}/.git"),
        };
        let plain: Vec<_> = evidence_globs(&repo, Some(&git))
            .iter()
            .map(|g| watcher(g, false).glob_pattern)
            .collect();
        let string = |s: &str| GlobPattern::String(s.to_owned());
        assert_eq!(
            plain,
            [
                string("/w[[]1]/[{]a[}]/.git/HEAD"),
                string("/w[[]1]/[{]a[}]/.git/refs/**"),
                string("/w[[]1]/[{]a[}]/.git/packed-refs"),
            ]
        );
        // A relative pattern's base is a URI, not a glob: left as it is.
        let relative: Vec<_> = evidence_globs(&repo, Some(&git))
            .iter()
            .map(|g| watcher(g, true).glob_pattern)
            .collect();
        let pattern = |base: &str, pattern: &str| {
            GlobPattern::Relative(RelativePattern {
                base_uri: OneOf::Right(Url::from_directory_path(base).unwrap()),
                pattern: pattern.to_owned(),
            })
        };
        assert_eq!(
            relative,
            [
                pattern("/w[1]/{a}/.git", "HEAD"),
                pattern("/w[1]/{a}/.git/refs", "**"),
                pattern("/w[1]/{a}/.git", "packed-refs"),
            ]
        );
    }

    /// A server driven in process: what it sends the client arrives on the
    /// receiver. `panicking` stands in for a defect in `load`.
    mod in_process {
        use futures::StreamExt;
        use serde_json::{Value, json};
        use tokio::sync::mpsc;
        use tower::Service;
        use tower_lsp::LspService;
        use tower_lsp::jsonrpc::Request;

        use super::*;

        #[allow(clippy::panic)]
        fn panicking(_: &Path, _: &StdMutex<BaseCache>) -> Load {
            panic!("a defect in loading");
        }

        struct Harness {
            service: LspService<LidServer>,
            sent: mpsc::UnboundedReceiver<Value>,
        }

        impl Harness {
            /// Initialize a server on `root` that asks for `lid/checkSummary`.
            async fn start(root: &Path, loader: Loader) -> Self {
                let (service, socket) =
                    LspService::new(|client| LidServer::with_loader(client, loader));
                let (tx, sent) = mpsc::unbounded_channel();
                tokio::spawn(socket.for_each(move |msg| {
                    let _ = tx.send(serde_json::to_value(msg).unwrap());
                    async {}
                }));
                let mut h = Self { service, sent };
                h.call(
                    Request::build("initialize")
                        .id(1)
                        .params(json!({
                            "capabilities": {},
                            "rootUri": Url::from_file_path(root).unwrap(),
                            "initializationOptions": {"checkSummary": true},
                        }))
                        .finish(),
                )
                .await;
                h.call(Request::build("initialized").params(json!({})).finish())
                    .await;
                h
            }

            async fn call(&mut self, req: Request) -> Option<Value> {
                futures::future::poll_fn(|cx| self.service.poll_ready(cx))
                    .await
                    .unwrap();
                let response = self.service.call(req).await.unwrap();
                response.map(|r| serde_json::to_value(r).unwrap())
            }

            /// The first message sent with `method`.
            async fn next(&mut self, method: &str) -> Value {
                let wait = async {
                    loop {
                        let msg = self.sent.recv().await.unwrap();
                        if msg["method"] == method {
                            return msg;
                        }
                    }
                };
                tokio::time::timeout(Duration::from_secs(10), wait)
                    .await
                    .unwrap()
            }
        }

        #[tokio::test]
        async fn a_panicking_discovery_is_a_load_error_in_the_summary() {
            let dir = tempfile::tempdir().unwrap();
            let mut h = Harness::start(dir.path(), panicking).await;
            let summary = h.next("lid/checkSummary").await;
            assert_eq!(summary["params"]["status"], "loadError", "{summary}");
            assert_eq!(summary["params"]["errors"], 1, "{summary}");
        }

        #[tokio::test]
        async fn a_command_whose_reload_panics_answers_with_a_warning_and_notifies() {
            let dir = tempfile::tempdir().unwrap();
            let arrows = dir.path().join("docs/arrows");
            std::fs::create_dir_all(&arrows).unwrap();
            std::fs::write(
                arrows.join("index.yaml"),
                "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
            )
            .unwrap();
            std::fs::write(arrows.join("auth.md"), "# auth\n").unwrap();
            let mut h = Harness::start(dir.path(), panicking).await;
            h.next("lid/checkSummary").await;

            let response = h
                .call(
                    Request::build("workspace/executeCommand")
                        .id(2)
                        .params(json!({
                            "command": navigator::COMMANDS[1],
                            "arguments": [{"segmentId": "auth", "status": "AUDITED"}],
                        }))
                        .finish(),
                )
                .await
                .unwrap();
            // The edit landed: success, with the failed reload as a warning.
            assert!(response["error"].is_null(), "{response}");
            assert_eq!(response["result"]["warning"], RELOAD_FAILED_WARNING);
            let index = std::fs::read_to_string(arrows.join("index.yaml")).unwrap();
            assert!(index.contains("status: AUDITED"), "{index}");
            h.next("lid/graphChanged").await;
        }

        static RELOAD_PANICS: AtomicBool = AtomicBool::new(false);

        fn panicking_when_switched(start: &Path, base_cache: &StdMutex<BaseCache>) -> Load {
            assert!(
                !RELOAD_PANICS.load(Ordering::SeqCst),
                "a defect in reloading"
            );
            load(start, base_cache)
        }

        /// The first summary was a good one, so only the reload's own
        /// summary can report the load error.
        #[tokio::test]
        async fn a_reload_that_panics_after_a_good_load_sends_a_load_error_and_blocks_lid_graph() {
            let dir = tempfile::tempdir().unwrap();
            let arrows = dir.path().join("docs/arrows");
            std::fs::create_dir_all(&arrows).unwrap();
            std::fs::write(
                arrows.join("index.yaml"),
                "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
            )
            .unwrap();
            std::fs::write(arrows.join("auth.md"), "# auth\n").unwrap();
            let mut h = Harness::start(dir.path(), panicking_when_switched).await;
            let first = h.next("lid/checkSummary").await;
            assert_ne!(first["params"]["status"], "loadError", "{first}");

            RELOAD_PANICS.store(true, Ordering::SeqCst);
            let response = h
                .call(
                    Request::build("workspace/executeCommand")
                        .id(2)
                        .params(json!({
                            "command": navigator::COMMANDS[1],
                            "arguments": [{"segmentId": "auth", "status": "AUDITED"}],
                        }))
                        .finish(),
                )
                .await
                .unwrap();
            assert!(response["error"].is_null(), "{response}");
            assert_eq!(response["result"]["warning"], RELOAD_FAILED_WARNING);
            let summary = h.next("lid/checkSummary").await;
            assert_eq!(summary["params"]["status"], "loadError", "{summary}");

            h.next("lid/graphChanged").await;

            // The snapshot is behind the edit, so lid/graph answers the load
            // error rather than draw a graph without it.
            let graph = h.service.inner().graph(GraphParams { root: None }).await;
            let error = graph.unwrap_err();
            assert_eq!(
                Some(&*error.message),
                check_summary::internal_error().message.as_deref()
            );

            // The next good reload clears the error and brings the edit in.
            RELOAD_PANICS.store(false, Ordering::SeqCst);
            let index = Url::from_file_path(arrows.join("index.yaml")).unwrap();
            h.call(
                Request::build("textDocument/didSave")
                    .params(json!({"textDocument": {"uri": index}}))
                    .finish(),
            )
            .await;
            h.next("lid/graphChanged").await;
            let graph = h
                .service
                .inner()
                .graph(GraphParams { root: None })
                .await
                .unwrap();
            let auth = graph.nodes.iter().find(|n| n.id == "auth").unwrap();
            assert_eq!(auth.status, "AUDITED", "{graph:?}");
        }

        static PANICKING_ONCE_CALLS: std::sync::atomic::AtomicUsize =
            std::sync::atomic::AtomicUsize::new(0);

        fn panicking_once(start: &Path, base_cache: &StdMutex<BaseCache>) -> Load {
            let calls = PANICKING_ONCE_CALLS.fetch_add(1, Ordering::SeqCst);
            assert!(calls > 0, "a defect in the first load");
            load(start, base_cache)
        }

        /// A discovery panic blocks lid/graph as a failed load does: it
        /// answers the load error and does not load again, until a reload
        /// succeeds.
        #[tokio::test]
        async fn lid_graph_after_a_panicking_discovery_answers_the_load_error_until_a_reload() {
            let dir = tempfile::tempdir().unwrap();
            let arrows = dir.path().join("docs/arrows");
            std::fs::create_dir_all(&arrows).unwrap();
            std::fs::write(
                arrows.join("index.yaml"),
                "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
            )
            .unwrap();
            std::fs::write(arrows.join("auth.md"), "# auth\n").unwrap();
            let mut h = Harness::start(dir.path(), panicking_once).await;
            let summary = h.next("lid/checkSummary").await;
            assert_eq!(summary["params"]["status"], "loadError", "{summary}");

            for _ in 0..2 {
                let error = h
                    .service
                    .inner()
                    .graph(GraphParams { root: None })
                    .await
                    .unwrap_err();
                assert_eq!(error.code, tower_lsp::jsonrpc::ErrorCode::InternalError);
                assert_eq!(
                    Some(&*error.message),
                    check_summary::internal_error().message.as_deref()
                );
            }
            assert_eq!(
                PANICKING_ONCE_CALLS.load(Ordering::SeqCst),
                1,
                "lid/graph loaded the project again"
            );

            let index = Url::from_file_path(arrows.join("index.yaml")).unwrap();
            h.call(
                Request::build("textDocument/didSave")
                    .params(json!({"textDocument": {"uri": index}}))
                    .finish(),
            )
            .await;
            h.next("lid/graphChanged").await;
            let graph = h
                .service
                .inner()
                .graph(GraphParams { root: None })
                .await
                .unwrap();
            assert!(graph.nodes.iter().any(|n| n.id == "auth"), "{graph:?}");
        }

        /// References and rename read the citing files on a blocking
        /// thread; they still find a file that is not open.
        #[tokio::test]
        async fn references_and_rename_read_closed_citing_files() {
            let dir = tempfile::tempdir().unwrap();
            let root = std::fs::canonicalize(dir.path()).unwrap();
            let write = |rel: &str, text: &str| {
                let p = root.join(rel);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            };
            write(
                "docs/arrows/index.yaml",
                "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
            );
            write("docs/arrows/auth.md", "# auth\n");
            let specs_text = "# auth\n\n- [x] **AUTH-001**: The system shall log in.\n";
            write("docs/intent/auth/auth-specs.md", specs_text);
            write("src/login.rs", "// @spec AUTH-001\nfn login() {}\n");
            let mut h = Harness::start(&root, load).await;
            let specs = Url::from_file_path(root.join("docs/intent/auth/auth-specs.md")).unwrap();
            let cited = Url::from_file_path(root.join("src/login.rs")).unwrap();
            h.call(
                Request::build("textDocument/didOpen")
                    .params(json!({"textDocument": {
                        "uri": specs, "languageId": "markdown", "version": 1, "text": specs_text,
                    }}))
                    .finish(),
            )
            .await;
            let at_id =
                json!({"textDocument": {"uri": specs}, "position": {"line": 2, "character": 10}});

            let mut params = at_id.clone();
            params["context"] = json!({"includeDeclaration": false});
            let refs = h
                .call(
                    Request::build("textDocument/references")
                        .id(2)
                        .params(params)
                        .finish(),
                )
                .await
                .unwrap();
            assert!(refs["result"].is_array(), "{refs}");
            let uris: Vec<&str> = refs["result"]
                .as_array()
                .unwrap()
                .iter()
                .map(|l| l["uri"].as_str().unwrap())
                .collect();
            assert_eq!(uris, [cited.as_str()], "{refs}");

            let mut params = at_id;
            params["newName"] = json!("AUTH-007");
            let edit = h
                .call(
                    Request::build("textDocument/rename")
                        .id(3)
                        .params(params)
                        .finish(),
                )
                .await
                .unwrap();
            let changes = &edit["result"]["changes"];
            for uri in [&cited, &specs] {
                let edits = changes[uri.as_str()].as_array().unwrap();
                assert_eq!(edits.len(), 1, "{edit}");
                assert_eq!(edits[0]["newText"], "AUTH-007", "{edit}");
            }

            let mut params = json!({"textDocument": {"uri": specs},
                "position": {"line": 2, "character": 10}});
            params["newName"] = json!("not an id");
            let bad = h
                .call(
                    Request::build("textDocument/rename")
                        .id(4)
                        .params(params)
                        .finish(),
                )
                .await
                .unwrap();
            assert_eq!(bad["error"]["code"], -32602, "{bad}");
            let message = bad["error"]["message"].as_str().unwrap();
            assert!(message.contains("not an id"), "{bad}");
        }

        /// A project whose `src/login.rs` cites AUTH-001 from
        /// `docs/intent/auth/auth-specs.md`, loaded by a started server.
        #[cfg(unix)]
        async fn auth_project() -> (tempfile::TempDir, PathBuf, Harness) {
            let dir = tempfile::tempdir().unwrap();
            let root = std::fs::canonicalize(dir.path()).unwrap();
            for (rel, text) in [
                (
                    "docs/arrows/index.yaml",
                    "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
                ),
                ("docs/arrows/auth.md", "# auth\n"),
                ("docs/intent/auth/auth-specs.md", AUTH_SPECS),
                ("src/login.rs", LOGIN),
            ] {
                let p = root.join(rel);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }
            let mut h = Harness::start(&root, load).await;
            h.next("lid/checkSummary").await;
            (dir, root, h)
        }

        #[cfg(unix)]
        const AUTH_SPECS: &str = "# auth\n\n- [x] **AUTH-001**: The system shall log in.\n";
        #[cfg(unix)]
        const LOGIN: &str = "// @spec AUTH-001\nfn login() {}\n";

        /// Answer `req` while the closed file at `fifo`, which the handler
        /// reads, is a FIFO that only yields `text` once a writer opens it.
        /// On this current-thread runtime the writer is a timer task, so it
        /// runs only if the handler's read leaves the runtime free; a read
        /// on the runtime thread blocks until a watchdog thread opens the
        /// FIFO instead, and the test fails.
        #[cfg(unix)]
        async fn answer_while_a_read_blocks(
            h: &mut Harness,
            fifo: &Path,
            text: &'static str,
            req: Request,
        ) -> Value {
            const RUNTIME: u8 = 1;
            const WATCHDOG: u8 = 2;
            std::fs::remove_file(fifo).unwrap();
            let made = std::process::Command::new("mkfifo")
                .arg(fifo)
                .status()
                .unwrap();
            assert!(made.success(), "mkfifo failed");
            let writer = Arc::new(std::sync::atomic::AtomicU8::new(0));
            // Opening a FIFO for writing blocks until the handler opens it
            // to read, so each writer is a thread of its own.
            let open_writer = |by: u8| {
                let (writer, fifo) = (Arc::clone(&writer), fifo.to_owned());
                move || {
                    if writer
                        .compare_exchange(0, by, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok()
                    {
                        std::thread::spawn(move || std::fs::write(fifo, text).unwrap());
                    }
                }
            };
            let watchdog = open_writer(WATCHDOG);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(5));
                watchdog();
            });
            let runtime = open_writer(RUNTIME);
            let (response, ()) = tokio::time::timeout(
                Duration::from_secs(20),
                futures::future::join(h.call(req), async {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    runtime();
                }),
            )
            .await
            .unwrap();
            assert_eq!(
                writer.load(Ordering::SeqCst),
                RUNTIME,
                "the handler read {} on the async runtime thread",
                fifo.display()
            );
            response.unwrap()
        }

        #[cfg(unix)]
        fn at_auth_001(specs: &Url) -> Value {
            json!({"textDocument": {"uri": specs}, "position": {"line": 2, "character": 10}})
        }

        #[cfg(unix)]
        async fn open(h: &mut Harness, uri: &Url, text: &str) {
            h.call(
                Request::build("textDocument/didOpen")
                    .params(json!({"textDocument": {
                        "uri": uri, "languageId": "markdown", "version": 1, "text": text,
                    }}))
                    .finish(),
            )
            .await;
        }

        #[cfg(unix)]
        #[tokio::test(flavor = "current_thread")]
        async fn references_read_citing_files_off_the_runtime_thread() {
            let (_dir, root, mut h) = auth_project().await;
            let specs = Url::from_file_path(root.join("docs/intent/auth/auth-specs.md")).unwrap();
            open(&mut h, &specs, AUTH_SPECS).await;
            let mut params = at_auth_001(&specs);
            params["context"] = json!({"includeDeclaration": false});
            let req = Request::build("textDocument/references")
                .id(2)
                .params(params)
                .finish();
            let refs =
                answer_while_a_read_blocks(&mut h, &root.join("src/login.rs"), LOGIN, req).await;
            let cited = Url::from_file_path(root.join("src/login.rs")).unwrap();
            assert_eq!(refs["result"][0]["uri"], cited.as_str(), "{refs}");
        }

        #[cfg(unix)]
        #[tokio::test(flavor = "current_thread")]
        async fn rename_reads_citing_files_off_the_runtime_thread() {
            let (_dir, root, mut h) = auth_project().await;
            let specs = Url::from_file_path(root.join("docs/intent/auth/auth-specs.md")).unwrap();
            open(&mut h, &specs, AUTH_SPECS).await;
            let mut params = at_auth_001(&specs);
            params["newName"] = json!("AUTH-007");
            let req = Request::build("textDocument/rename")
                .id(2)
                .params(params)
                .finish();
            let edit =
                answer_while_a_read_blocks(&mut h, &root.join("src/login.rs"), LOGIN, req).await;
            let cited = Url::from_file_path(root.join("src/login.rs")).unwrap();
            let edits = &edit["result"]["changes"][cited.as_str()];
            assert_eq!(edits[0]["newText"], "AUTH-007", "{edit}");
        }

        #[cfg(unix)]
        #[tokio::test(flavor = "current_thread")]
        async fn code_actions_read_spec_files_off_the_runtime_thread() {
            let (_dir, root, mut h) = auth_project().await;
            let src = Url::from_file_path(root.join("src/new.rs")).unwrap();
            open(&mut h, &src, "// @spec AUTH-999\n").await;
            let range = json!({"start": {"line": 0, "character": 9},
                "end": {"line": 0, "character": 17}});
            let req = Request::build("textDocument/codeAction")
                .id(2)
                .params(json!({
                    "textDocument": {"uri": src},
                    "range": range,
                    "context": {"diagnostics": [{
                        "range": range,
                        "source": env!("CARGO_PKG_NAME"),
                        "code": "reverse-orphan",
                        "message": "unknown spec AUTH-999",
                    }]},
                }))
                .finish();
            let specs = root.join("docs/intent/auth/auth-specs.md");
            let actions = answer_while_a_read_blocks(&mut h, &specs, AUTH_SPECS, req).await;
            let title = actions["result"][0]["title"].as_str().unwrap_or_default();
            assert!(title.starts_with("Add AUTH-999 to"), "{actions}");
        }

        /// The handlers' file reads must not run on the async worker.
        #[tokio::test(flavor = "current_thread")]
        async fn blocking_runs_off_the_runtime_thread() {
            let (service, _socket) = LspService::new(LidServer::new);
            let here = std::thread::current().id();
            let there = service
                .inner()
                .blocking(|_| std::thread::current().id())
                .await
                .unwrap();
            assert_ne!(there, here);
        }

        #[tokio::test]
        async fn a_panicking_blocking_task_is_an_internal_error() {
            let (service, _socket) = LspService::new(LidServer::new);
            #[allow(clippy::panic)]
            let err = service
                .inner()
                .blocking::<()>(|_| panic!("a defect in a handler"))
                .await
                .unwrap_err();
            assert_eq!(err.code, tower_lsp::jsonrpc::ErrorCode::InternalError);
            assert!(err.message.contains("request task failed"), "{err:?}");
        }
    }

    fn repo_with_settings(settings: &str) -> (tempfile::TempDir, LidRepo) {
        let dir = tempfile::tempdir().unwrap();
        let arrows = dir.path().join("docs/arrows");
        std::fs::create_dir_all(&arrows).unwrap();
        std::fs::write(
            arrows.join("index.yaml"),
            format!("schema_version: 2\narrows: {{}}\n{settings}"),
        )
        .unwrap();
        let repo = LidRepo::discover(dir.path()).unwrap();
        (dir, repo)
    }

    #[test]
    fn the_settings_results_and_base_are_watched() {
        let (_dir, repo) = repo_with_settings(
            "settings:\n  results: [reports/*.xml, ./build/test-results/**/*.xml]\n  base: main\n",
        );
        assert_eq!(
            evidence_globs(&repo, None)
                .iter()
                .map(WatchGlob::plain)
                .collect::<Vec<_>>(),
            [
                "**/reports/*.xml",
                "**/build/test-results/**/*.xml",
                "**/.git/HEAD",
                "**/.git/refs/**",
                "**/.git/packed-refs"
            ]
        );
        let (_dir, repo) = repo_with_settings("");
        assert_eq!(evidence_globs(&repo, None), []);
    }

    // Unix paths.
    #[cfg(unix)]
    #[test]
    fn the_base_refs_are_watched_where_git_keeps_them() {
        let (_dir, repo) = repo_with_settings("settings:\n  base: main\n");
        let git = GitDirs {
            git_dir: PathBuf::from("/repo/.git/worktrees/w"),
            common_dir: PathBuf::from("/repo/.git"),
        };
        let globs = evidence_globs(&repo, Some(&git));
        assert_eq!(
            globs.iter().map(WatchGlob::plain).collect::<Vec<_>>(),
            [
                "/repo/.git/worktrees/w/HEAD",
                "/repo/.git/refs/**",
                "/repo/.git/packed-refs"
            ]
        );
        // Outside the workspace only a relative pattern is matched.
        let relative: Vec<_> = globs
            .iter()
            .map(|g| watcher(g, true).glob_pattern)
            .collect();
        let pattern = |base: &str, pattern: &str| {
            GlobPattern::Relative(RelativePattern {
                base_uri: OneOf::Right(Url::from_directory_path(base).unwrap()),
                pattern: pattern.to_owned(),
            })
        };
        assert_eq!(
            relative,
            [
                pattern("/repo/.git/worktrees/w", "HEAD"),
                pattern("/repo/.git/refs", "**"),
                pattern("/repo/.git", "packed-refs"),
            ]
        );
        assert_eq!(
            watcher(
                &WatchGlob::Under {
                    dir: PathBuf::from("/repo/.git"),
                    pattern: "HEAD"
                },
                false
            )
            .glob_pattern,
            GlobPattern::String("/repo/.git/HEAD".to_owned())
        );
        assert_eq!(
            watcher(&WatchGlob::Workspace("**/reports/*.xml".to_owned()), true).glob_pattern,
            GlobPattern::String("**/reports/*.xml".to_owned())
        );
    }

    /// Run git in `dir` with a fixed identity, ignoring a repository the
    /// environment names (git sets `GIT_DIR` in hooks).
    fn git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_COMMON_DIR")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=lid", "-c", "user.email=lid@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn a_reload_reuses_the_base_project_while_its_commit_stays() {
        let (dir, _repo) = repo_with_settings("settings:\n  base: HEAD\n");
        git(dir.path(), &["init", "-q"]);
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-q", "-m", "base"]);
        let cache = StdMutex::new(BaseCache::default());
        for _ in 0..2 {
            assert!(matches!(load(dir.path(), &cache), Load::Loaded(..)));
        }
        assert_eq!(cache.lock().unwrap().extractions(), 1);
    }

    #[test]
    fn buffer_classification_goes_by_path() {
        assert!(is_index_buffer(&url("/p/docs/arrows/index.yaml")));
        assert!(!is_index_buffer(&url("/p/src/index.yaml")));
        assert!(!is_index_buffer(&url("/p/docs/arrows/index.yaml.bak")));
        assert!(is_arrow_doc_buffer(&url("/p/docs/arrows/auth.md")));
        assert!(!is_arrow_doc_buffer(&url(
            "/p/docs/intent/auth/auth-specs.md"
        )));
        assert!(!is_arrow_doc_buffer(&url("/p/docs/arrows/index.yaml")));
    }

    /// Whether the main task ran while the live recompute read a file.
    #[cfg(unix)]
    static RAN_DURING_READ: AtomicBool = AtomicBool::new(false);

    #[cfg(unix)]
    #[tokio::test(flavor = "current_thread")]
    async fn the_live_recompute_reads_files_off_the_async_thread() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let w = |rel: &str, text: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        w(
            "docs/arrows/index.yaml",
            "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
        );
        w("docs/arrows/auth.md", "# auth\n");
        w(
            "docs/intent/auth/auth-specs.md",
            "# auth\n\n- [x] **AUTH-001**: a.\n",
        );
        let cited = "// @spec AUTH-001\n#[test]\nfn a() {}\n";
        w("tests/a.rs", cited);
        let repo = Arc::new(LidRepo::discover(&root).unwrap());
        lid_core::stamp::stamp(&repo, None, "ok").unwrap();
        // The cited test file becomes a pipe: reading it waits for a writer.
        let test = root.join("tests/a.rs");
        std::fs::remove_file(&test).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(&test)
            .status()
            .unwrap();
        assert!(made.success());
        let writer = std::thread::spawn({
            let test = test.clone();
            move || {
                std::thread::sleep(Duration::from_secs(2));
                let ran = RAN_DURING_READ.load(Ordering::SeqCst);
                std::fs::write(&test, cited).unwrap();
                ran
            }
        });

        let (service, _socket) = tower_lsp::LspService::new(LidServer::new);
        let state = Arc::clone(&service.inner().state);
        let live = tokio::spawn(async move { state.current_live(&repo).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        RAN_DURING_READ.store(true, Ordering::SeqCst);
        let live = live.await.unwrap();
        assert!(writer.join().unwrap(), "the read blocked the async thread");
        assert!(live.is_empty(), "{live:?}");
    }

    /// A writer into a shared buffer, for capturing logs.
    #[derive(Clone)]
    struct Capture(Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for Capture {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_baseline_the_live_recompute_cannot_read_is_logged() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let arrows = root.join("docs/arrows");
        std::fs::create_dir_all(&arrows).unwrap();
        std::fs::write(
            arrows.join("index.yaml"),
            "schema_version: 2\nsettings:\n  baseline: missing.json\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
        )
        .unwrap();
        std::fs::write(arrows.join("auth.md"), "# auth\n").unwrap();
        let repo = LidRepo::discover(&root).unwrap();
        let out = Capture(Arc::default());
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_writer({
                let out = out.clone();
                move || out.clone()
            })
            .finish();
        tracing::subscriber::with_default(subscriber, || live_staleness(&repo, &[]));
        let logged = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        assert!(logged.contains("settings.baseline not applied"), "{logged}");
    }

    static LOADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static RELEASE_FIRST: AtomicBool = AtomicBool::new(false);

    /// A load whose first call waits for `RELEASE_FIRST`; each call fails
    /// with a load error on `/g<n>`, so the stored state names the load
    /// that produced it.
    fn held_up_load(_: &Path, _: &StdMutex<BaseCache>) -> Load {
        let n = LOADS.fetch_add(1, Ordering::SeqCst) + 1;
        if n == 1 {
            while !RELEASE_FIRST.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let root = PathBuf::from(format!("/g{n}"));
        Load::Failed {
            map: WorkspaceMap::from([(root.join("index.yaml"), Vec::new())]),
            root,
            message: format!("g{n}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_older_reload_does_not_overwrite_a_newer_one() {
        let (service, _socket) =
            tower_lsp::LspService::new(|client| LidServer::with_loader(client, held_up_load));
        let state = Arc::clone(&service.inner().state);
        state.repo_root.set(PathBuf::from("/repo")).unwrap();

        let first = state.reload_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let older = tokio::spawn({
            let state = Arc::clone(&state);
            async move { state.reload_now(first).await }
        });
        while LOADS.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let second = state.reload_gen.fetch_add(1, Ordering::SeqCst) + 1;
        assert_eq!(state.reload_now(second).await, Reload::Applied);
        RELEASE_FIRST.store(true, Ordering::SeqCst);

        assert_eq!(older.await.unwrap(), Reload::Superseded);
        assert_eq!(state.last_load_error.lock().await.as_deref(), Some("g2"));
        let stored: Vec<PathBuf> = state.workspace_diags.read().await.keys().cloned().collect();
        assert_eq!(stored, [PathBuf::from("/g2/index.yaml")]);
    }

    static COMMAND_LOADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static RELEASE_COMMAND_LOAD: AtomicBool = AtomicBool::new(false);

    /// The real load, whose first call waits for `RELEASE_COMMAND_LOAD`.
    fn held_up_real_load(start: &Path, base_cache: &StdMutex<BaseCache>) -> Load {
        if COMMAND_LOADS.fetch_add(1, Ordering::SeqCst) == 0 {
            while !RELEASE_COMMAND_LOAD.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        load(start, base_cache)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_command_whose_reload_is_superseded_still_stores_its_edit() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let arrows = root.join("docs/arrows");
        std::fs::create_dir_all(&arrows).unwrap();
        std::fs::write(
            arrows.join("index.yaml"),
            "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
        )
        .unwrap();
        std::fs::write(arrows.join("auth.md"), "# auth\n").unwrap();
        let (service, _socket) =
            tower_lsp::LspService::new(|client| LidServer::with_loader(client, held_up_real_load));
        let state = Arc::clone(&service.inner().state);
        state.repo_root.set(root).unwrap();

        let command = tokio::spawn(Arc::clone(&state).run_navigator_command(
            "lid.navigator.addSpec".to_owned(),
            serde_json::json!({"segmentId": "auth", "specId": "AUTH-001", "text": "one"}),
        ));
        while COMMAND_LOADS.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        // A watcher event for the command's own write supersedes its reload.
        state.reload_gen.fetch_add(1, Ordering::SeqCst);
        RELEASE_COMMAND_LOAD.store(true, Ordering::SeqCst);
        command.await.unwrap().unwrap();

        let repo = state.repo.read().await.clone().unwrap();
        let graph = lid_core::navigator::build_graph(&repo);
        let auth = graph.nodes.iter().find(|n| n.id == "auth").unwrap();
        let ids: Vec<&str> = auth
            .spec_items
            .iter()
            .flatten()
            .map(|i| i.id.as_str())
            .collect();
        assert_eq!(ids, ["AUTH-001"]);
    }

    static RELOAD_LOADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static DISCOVERY_LOADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// A load that fails at once with the error `older`.
    fn older_load_error() -> Load {
        let root = PathBuf::from("/older");
        Load::Failed {
            map: WorkspaceMap::from([(root.join("index.yaml"), Vec::new())]),
            root,
            message: "older".to_owned(),
        }
    }

    fn counted_reload_load(_: &Path, _: &StdMutex<BaseCache>) -> Load {
        RELOAD_LOADS.fetch_add(1, Ordering::SeqCst);
        older_load_error()
    }

    fn counted_discovery_load(_: &Path, _: &StdMutex<BaseCache>) -> Load {
        DISCOVERY_LOADS.fetch_add(1, Ordering::SeqCst);
        older_load_error()
    }

    /// Start `apply` while the test holds `publish_lock`, wait until its load
    /// is done and it waits for the lock, then request a newer reload and
    /// release the lock. The newer request lands after any generation check
    /// made before the lock, so only a check made under it sees it.
    async fn overtake_while_waiting_for_the_lock<T: Send + 'static>(
        state: &Arc<State>,
        loads: &std::sync::atomic::AtomicUsize,
        apply: impl std::future::Future<Output = T> + Send + 'static,
    ) -> T {
        let publishing = state.publish_lock.lock().await;
        let task = tokio::spawn(apply);
        while loads.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        state.reload_gen.fetch_add(1, Ordering::SeqCst);
        drop(publishing);
        task.await.unwrap()
    }

    fn state_with(loader: Loader) -> (tower_lsp::LspService<LidServer>, Arc<State>) {
        let (service, _socket) =
            tower_lsp::LspService::new(|client| LidServer::with_loader(client, loader));
        let state = Arc::clone(&service.inner().state);
        (service, state)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_overtaken_reload_does_not_store_its_older_snapshot() {
        let (_service, state) = state_with(counted_reload_load);
        state.repo_root.set(PathBuf::from("/repo")).unwrap();
        let generation = state.reload_gen.fetch_add(1, Ordering::SeqCst) + 1;

        let outcome = overtake_while_waiting_for_the_lock(&state, &RELOAD_LOADS, {
            let state = Arc::clone(&state);
            async move { state.reload_now(generation).await }
        })
        .await;

        assert_eq!(outcome, Reload::Superseded);
        assert_eq!(*state.last_load_error.lock().await, None);
        assert!(state.workspace_diags.read().await.is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_discovery_overtaken_by_a_reload_does_not_store_its_result() {
        let (_service, state) = state_with(counted_discovery_load);

        let found = overtake_while_waiting_for_the_lock(&state, &DISCOVERY_LOADS, {
            let state = Arc::clone(&state);
            async move { state.discover_and_store(PathBuf::from("/repo")).await }
        })
        .await;

        assert!(found.is_none());
        assert_eq!(*state.last_load_error.lock().await, None);
        assert!(state.workspace_diags.read().await.is_empty());
        assert!(state.repo_root.get().is_none());
    }

    /// What a test saw of one `publishDiagnostics`.
    #[derive(Debug)]
    struct Publish {
        uri: String,
        version: Option<i64>,
        diagnostics: usize,
    }

    /// An initialized server on a LID repo with no specs, and every
    /// `publishDiagnostics` it sends. The tests hold `publish_lock` as a
    /// reload does, so a publish that does not wait for it shows up early.
    struct Harness {
        _dir: tempfile::TempDir,
        _service: tower_lsp::LspService<LidServer>,
        state: Arc<State>,
        repo: Box<LidRepo>,
        uri: Url,
        published: Arc<std::sync::Mutex<Vec<Publish>>>,
    }

    impl Harness {
        async fn start() -> Self {
            use futures::StreamExt;
            use tower::Service;

            let dir = tempfile::tempdir().unwrap();
            let root = std::fs::canonicalize(dir.path()).unwrap();
            std::fs::create_dir_all(root.join("docs/arrows")).unwrap();
            std::fs::write(
                root.join("docs/arrows/index.yaml"),
                "schema_version: 2\narrows: {}\n",
            )
            .unwrap();
            let repo = Box::new(LidRepo::discover(&root).unwrap());
            let uri = Url::from_file_path(root.join("src/x.rs")).unwrap();

            let (mut service, mut socket) = tower_lsp::LspService::new(LidServer::new);
            let state = Arc::clone(&service.inner().state);
            let published = Arc::new(std::sync::Mutex::new(Vec::new()));
            tokio::spawn({
                let published = Arc::clone(&published);
                async move {
                    while let Some(message) = socket.next().await {
                        if message.method() != "textDocument/publishDiagnostics" {
                            continue;
                        }
                        let params = message.params().unwrap();
                        published.lock().unwrap().push(Publish {
                            uri: params["uri"].as_str().unwrap().to_owned(),
                            version: params["version"].as_i64(),
                            diagnostics: params["diagnostics"].as_array().unwrap().len(),
                        });
                    }
                }
            });
            std::future::poll_fn(|cx| service.poll_ready(cx))
                .await
                .unwrap();
            let initialize = tower_lsp::jsonrpc::Request::build("initialize")
                .params(serde_json::json!({ "capabilities": {} }))
                .id(1)
                .finish();
            service.call(initialize).await.unwrap();
            Self {
                _dir: dir,
                _service: service,
                state,
                repo,
                uri,
                published,
            }
        }

        fn server(&self) -> LidServer {
            LidServer {
                state: Arc::clone(&self.state),
            }
        }

        /// Run every other task until it finishes or waits (the runtime has
        /// one thread, so they run only while this one yields).
        async fn settle() {
            for _ in 0..50 {
                tokio::task::yield_now().await;
            }
        }

        /// The (version, diagnostic count) of each publish for the buffer.
        fn publishes(&self) -> Vec<(Option<i64>, usize)> {
            self.published
                .lock()
                .unwrap()
                .iter()
                .filter(|p| p.uri == self.uri.as_str())
                .map(|p| (p.version, p.diagnostics))
                .collect()
        }

        fn clear(&self) {
            self.published.lock().unwrap().clear();
        }
    }

    const UNKNOWN_CITATION: &str = "// @spec NOPE-001\n";

    /// Only JSON and code the citation scan skips are dropped; the
    /// baseline, `settings.results`, git refs and every other kind of file
    /// reload, wherever they are.
    #[tokio::test(flavor = "current_thread")]
    async fn a_change_the_project_does_not_read_schedules_no_reload() {
        use tower_lsp::lsp_types::{DidChangeWatchedFilesParams, FileChangeType, FileEvent};
        let h = Harness::start().await;
        let root = h.repo.root.clone();
        // `.gitignore` applies only inside a git repository.
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".gitignore"), "target/\n").unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let mut repo = h.repo.clone();
        repo.index.settings.baseline = Some("lid-baseline.json".into());
        repo.index.settings.results = vec!["target/surefire/*.xml".into()];
        h.state.store_repo(repo).await;
        let event = |path: PathBuf| FileEvent {
            uri: Url::from_file_path(path).unwrap(),
            typ: FileChangeType::CHANGED,
        };
        let batch = |paths: Vec<PathBuf>| DidChangeWatchedFilesParams {
            changes: paths.into_iter().map(event).collect(),
        };
        let server = h.server();
        let unread = [
            vec![root.join(".vscode/settings.json")],
            vec![root.join("target/debug/.fingerprint/x.json")],
            vec![root.join("target/debug/build/x/out/gen.rs")],
            vec![root.join("target/gen.ts")],
            vec![root.join(".hidden/x.py")],
            vec![elsewhere.path().join("gen.rs")],
            vec![root.join("target/a.rs"), root.join("target/b.json")],
        ];
        for paths in unread {
            let before = h.state.reload_gen.load(Ordering::SeqCst);
            server.did_change_watched_files(batch(paths.clone())).await;
            assert_eq!(
                h.state.reload_gen.load(Ordering::SeqCst),
                before,
                "{paths:?}"
            );
        }
        let read = [
            vec![root.join("lid-baseline.json")],
            vec![root.join("evals/a.json")],
            vec![root.join("src/x.rs")],
            vec![root.join("target/surefire/report.xml")],
            vec![root.join(".git/HEAD")],
            vec![root.join(".git/refs/heads/main")],
            vec![elsewhere.path().join(".git/refs/heads/main")],
            vec![elsewhere.path().join("packed-refs")],
            vec![root.join("target/gen.rs"), root.join("src/x.rs")],
        ];
        for paths in read {
            let before = h.state.reload_gen.load(Ordering::SeqCst);
            server.did_change_watched_files(batch(paths.clone())).await;
            assert_eq!(
                h.state.reload_gen.load(Ordering::SeqCst),
                before + 1,
                "{paths:?}"
            );
        }
    }

    /// A file in a deleted folder, named through a symlink to the
    /// workspace, still lies under the root, so its deletion reloads.
    #[cfg(unix)]
    #[tokio::test(flavor = "current_thread")]
    async fn a_deleted_folder_named_through_a_symlink_reloads() {
        use tower_lsp::lsp_types::{DidChangeWatchedFilesParams, FileChangeType, FileEvent};
        let h = Harness::start().await;
        let root = h.repo.root.clone();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".gitignore"), "target/\n").unwrap();
        h.state.store_repo(h.repo.clone()).await;
        let elsewhere = tempfile::tempdir().unwrap();
        let link = elsewhere.path().join("link");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        let before = h.state.reload_gen.load(Ordering::SeqCst);
        h.server()
            .did_change_watched_files(DidChangeWatchedFilesParams {
                changes: vec![FileEvent {
                    uri: Url::from_file_path(link.join("src/gone/x.rs")).unwrap(),
                    typ: FileChangeType::DELETED,
                }],
            })
            .await;
        assert_eq!(h.state.reload_gen.load(Ordering::SeqCst), before + 1);
    }

    /// A baseline that is slow to read (here a FIFO no one writes to yet)
    /// holds up only the edit that reads it, not the server's one thread.
    #[cfg(unix)]
    #[tokio::test(flavor = "current_thread")]
    async fn an_edit_reads_the_baseline_off_the_server_thread() {
        let h = Harness::start().await;
        let fifo = h.repo.root.join("b.json");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        let mut repo = h.repo.clone();
        repo.index.settings.baseline = Some("b.json".into());
        h.state.store_repo(repo).await;
        let _ = h
            .state
            .store
            .upsert(h.uri.as_str(), UNKNOWN_CITATION.into(), 1);

        let free = Arc::new(AtomicBool::new(false));
        let watchdog = std::thread::spawn({
            let free = Arc::clone(&free);
            move || {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let was_free = free.load(Ordering::SeqCst);
                // Opening read-write never blocks, and closing it gives the
                // reader end of file.
                drop(
                    std::fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(&fifo)
                        .unwrap(),
                );
                was_free
            }
        });
        let edit = tokio::spawn({
            let server = h.server();
            let uri = h.uri.clone();
            async move { server.publish_diagnostics_for(uri).await }
        });
        Harness::settle().await;
        free.store(true, Ordering::SeqCst);
        let was_free = watchdog.join().unwrap();
        edit.await.unwrap();
        assert!(
            was_free,
            "the edit blocked the server thread on the baseline"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn an_edit_during_a_reload_uses_the_reloaded_repo() {
        let h = Harness::start().await;
        h.state.store_repo(h.repo.clone()).await;
        let _ = h
            .state
            .store
            .upsert(h.uri.as_str(), UNKNOWN_CITATION.into(), 1);

        let reloading = h.state.publish_lock.lock().await;
        let edit = tokio::spawn({
            let server = h.server();
            let uri = h.uri.clone();
            async move { server.publish_diagnostics_for(uri).await }
        });
        Harness::settle().await;
        // The reload finds the repo gone and drops it.
        *h.state.repo.write().await = None;
        h.state
            .publish_workspace_locked(WorkspaceMap::new(), false, check_summary::no_project())
            .await;
        drop(reloading);
        edit.await.unwrap();
        Harness::settle().await;

        let publishes = h.publishes();
        assert_eq!(publishes.last(), Some(&(Some(1), 0)), "{publishes:?}");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn an_edit_during_a_reload_publishes_after_it() {
        let h = Harness::start().await;
        h.state.store_repo(h.repo.clone()).await;
        let _ = h
            .state
            .store
            .upsert(h.uri.as_str(), "fn a() {}\n".into(), 1);

        let reloading = h.state.publish_lock.lock().await;
        let _ = h
            .state
            .store
            .upsert(h.uri.as_str(), UNKNOWN_CITATION.into(), 2);
        let edit = tokio::spawn({
            let server = h.server();
            let uri = h.uri.clone();
            async move { server.publish_diagnostics_for(uri).await }
        });
        Harness::settle().await;
        // The reload's publish of the buffer, from the text it read before the edit.
        h.state
            .client
            .publish_diagnostics(h.uri.clone(), Vec::new(), Some(1))
            .await;
        drop(reloading);
        edit.await.unwrap();
        Harness::settle().await;

        let publishes = h.publishes();
        assert_eq!(publishes.last(), Some(&(Some(2), 1)), "{publishes:?}");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_close_during_a_reload_publishes_after_it() {
        let h = Harness::start().await;
        h.state.store_repo(h.repo.clone()).await;
        let _ = h
            .state
            .store
            .upsert(h.uri.as_str(), UNKNOWN_CITATION.into(), 1);

        let reloading = h.state.publish_lock.lock().await;
        let close = tokio::spawn({
            let server = h.server();
            let uri = h.uri.clone();
            async move {
                server
                    .did_close(DidCloseTextDocumentParams {
                        text_document: tower_lsp::lsp_types::TextDocumentIdentifier { uri },
                    })
                    .await;
            }
        });
        Harness::settle().await;
        // The reload's publish of the buffer, from a snapshot taken before the close.
        h.state
            .client
            .publish_diagnostics(h.uri.clone(), Vec::new(), Some(1))
            .await;
        drop(reloading);
        close.await.unwrap();
        Harness::settle().await;

        let publishes = h.publishes();
        assert_eq!(publishes.last(), Some(&(None, 0)), "{publishes:?}");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_buffer_closed_while_its_publish_waits_is_not_published() {
        let h = Harness::start().await;
        h.state.store_repo(h.repo.clone()).await;
        let _ = h
            .state
            .store
            .upsert(h.uri.as_str(), UNKNOWN_CITATION.into(), 1);
        h.clear();

        let reloading = h.state.publish_lock.lock().await;
        let edit = tokio::spawn({
            let server = h.server();
            let uri = h.uri.clone();
            async move { server.publish_diagnostics_for(uri).await }
        });
        Harness::settle().await;
        let close = tokio::spawn({
            let server = h.server();
            let uri = h.uri.clone();
            async move {
                server
                    .did_close(DidCloseTextDocumentParams {
                        text_document: tower_lsp::lsp_types::TextDocumentIdentifier { uri },
                    })
                    .await;
            }
        });
        Harness::settle().await;
        drop(reloading);
        edit.await.unwrap();
        close.await.unwrap();
        Harness::settle().await;

        assert_eq!(h.publishes(), [(None, 0)]);
    }
}
