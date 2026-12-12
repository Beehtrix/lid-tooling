use std::path::{Component, Path, PathBuf};

use lid_core::{LidError, LidRepo};

use crate::error::McpToolError;

/// Loads LID projects for the tools.
///
/// Every call reads the project from disk. Agents edit spec files, design docs
/// and code with their own file tools between calls, and the server gets no
/// file events, so a kept snapshot would answer from files that have changed.
#[derive(Debug, Default)]
pub struct RepoRegistry;

impl RepoRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    /// Discover the project containing `path`, as it is on disk now.
    pub async fn load(&self, path: &str) -> Result<LidRepo, McpToolError> {
        let canonical =
            std::fs::canonicalize(path).map_err(|_| McpToolError::NotALidRepo(path.to_owned()))?;

        tokio::task::spawn_blocking(move || LidRepo::discover(&canonical))
            .await
            .map_err(|e| McpToolError::NotALidRepo(e.to_string()))?
            .map_err(|e| match e {
                LidError::NotALidRepo { .. } => McpToolError::NotALidRepo(path.to_owned()),
                LidError::UnsupportedSchemaVersion { found, supported } => {
                    McpToolError::UnsupportedSchemaVersion { found, supported }
                }
                // The index was found, so the root is right: the files are not.
                other => McpToolError::InvalidIndex(other.to_string()),
            })
    }

    /// Resolve `path`, relative to the root of the project containing
    /// `project_root`, to a file inside that project.
    ///
    /// Refuses absolute paths and `..`, and canonicalizes the result so a
    /// symlink cannot lead out of the project. `project_root` must be in a
    /// LID project; any other directory is refused.
    pub async fn resolve_file(
        &self,
        project_root: &str,
        path: &str,
    ) -> Result<PathBuf, McpToolError> {
        let rel = Path::new(path);
        check_relative(path)?;
        let root = self.load(project_root).await?.root;
        let root = std::fs::canonicalize(&root)?;
        let file = std::fs::canonicalize(root.join(rel))?;
        // Check the resolved path too: an in-project symlink can lead to a
        // hidden file (`notes.md -> ../.env`) that `check_relative` never saw.
        let Ok(inside) = file.strip_prefix(&root) else {
            return Err(McpToolError::PathOutsideProject(path.to_owned()));
        };
        if inside.components().any(|c| is_hidden(&c)) {
            return Err(McpToolError::PathOutsideProject(format!(
                "'{path}' resolves to a hidden file or a path under a hidden directory"
            )));
        }
        Ok(file)
    }

    /// Resolve `pattern`, a root-relative path or a glob with `*` and `**`,
    /// to the files inside the project it names, under the same rules as
    /// [`Self::resolve_file`]: hidden files and anything a symlink leads
    /// out of the project to are never matched.
    pub async fn resolve_glob(
        &self,
        project_root: &str,
        pattern: &str,
    ) -> Result<Vec<PathBuf>, McpToolError> {
        check_relative(pattern)?;
        if !pattern.contains(['*', '?', '[', '{']) {
            return Ok(vec![self.resolve_file(project_root, pattern).await?]);
        }
        let root = self.load(project_root).await?.root;
        let root = std::fs::canonicalize(&root)?;
        let found = lid_core::junit::expand(&root, pattern)
            .map_err(|e| McpToolError::InvalidInput(e.to_string()))?;
        let mut files = Vec::new();
        for file in found {
            let Ok(file) = std::fs::canonicalize(&file) else {
                continue;
            };
            let Ok(rel) = file.strip_prefix(&root) else {
                continue;
            };
            if rel.components().any(|c| is_hidden(&c)) {
                continue;
            }
            files.push(file);
        }
        if files.is_empty() {
            return Err(McpToolError::InvalidInput(format!(
                "no file in the project matches `{pattern}`"
            )));
        }
        Ok(files)
    }

    /// Load the project at `root` after a write, returning why it no longer
    /// loads, if it doesn't, so the write tool can report it.
    pub async fn reload_error(&self, root: &Path) -> Option<String> {
        self.load(&root.to_string_lossy())
            .await
            .err()
            .map(|e| e.to_string())
    }
}

fn is_hidden(c: &Component<'_>) -> bool {
    matches!(c, Component::Normal(n) if n.to_string_lossy().starts_with('.'))
}

/// Refuse absolute paths, `..`, and hidden files or directories.
fn check_relative(path: &str) -> Result<(), McpToolError> {
    let rel = Path::new(path);
    if rel
        .components()
        .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(McpToolError::PathOutsideProject(format!(
            "'{path}' must be relative to the project root, without '..'"
        )));
    }
    // LID never reads hidden files (docs/project-layout.md §Ignore rules),
    // and they are where secrets live: `.env`, `.git/config`, `.npmrc`.
    if rel.components().any(|c| is_hidden(&c)) {
        return Err(McpToolError::PathOutsideProject(format!(
            "'{path}' is a hidden file or under a hidden directory"
        )));
    }
    Ok(())
}
