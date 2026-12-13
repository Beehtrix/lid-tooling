//! Read a project as it was at an earlier git revision.
//!
//! `project_at` writes the files of a commit into a temporary directory
//! with `git ls-tree` and `git cat-file`, so the user's repository, index and
//! worktrees are never touched. The `lost-links` comparison loads the base project
//! from there.

use std::io::{self, BufRead, BufReader, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use thiserror::Error;

/// Why a revision's tree could not be extracted.
#[derive(Debug, Error)]
pub enum GitError {
    /// `git` could not be started.
    #[error("cannot run `{program}`: {source} (is it installed and on PATH?)")]
    NotFound {
        program: &'static str,
        #[source]
        source: io::Error,
    },
    /// The project is not inside a git work tree.
    #[error("{} is not inside a git repository: {stderr}", path.display())]
    NotARepo { path: PathBuf, stderr: String },
    /// The revision does not name a commit.
    #[error("unknown revision `{rev}`: {stderr}")]
    UnknownRevision { rev: String, stderr: String },
    /// Reading the tree or its files failed.
    #[error("extracting `{rev}` failed: {stderr}")]
    Extract { rev: String, stderr: String },
    /// A filesystem error around the temporary directory.
    #[error("io error at {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// Variables that point git at a repository other than the one `-C` finds.
/// Git exports some of them to hooks (`GIT_DIR` in a pre-push hook), so
/// `lidc check --base` run from a hook would otherwise read the wrong repo.
const REPO_ENV: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
];

fn git(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    for var in REPO_ENV {
        cmd.env_remove(var);
    }
    cmd.arg("-C").arg(dir);
    cmd
}

fn output(cmd: &mut Command, program: &'static str) -> Result<std::process::Output, GitError> {
    cmd.stdin(Stdio::null())
        .output()
        .map_err(|source| GitError::NotFound { program, source })
}

fn trimmed(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_owned()
}

/// Extract the repository's tree at `rev` into a new temporary directory.
///
/// Returns the directory (deleted when dropped) and the LID project root
/// inside it: `root`'s path relative to the top of its git work tree, so a
/// project in a subdirectory of the repository is found at the same place.
///
/// # Errors
/// See [`GitError`]: git missing, `root` outside a git repository, `rev`
/// not naming a commit, or the extraction failing.
pub(crate) fn project_at(root: &Path, rev: &str) -> Result<(tempfile::TempDir, PathBuf), GitError> {
    let io_err = |path: &Path| {
        let path = path.to_path_buf();
        move |source| GitError::Io { path, source }
    };
    let out = output(git(root).args(["rev-parse", "--show-toplevel"]), "git")?;
    if !out.status.success() {
        return Err(GitError::NotARepo {
            path: root.to_path_buf(),
            stderr: trimmed(&out.stderr),
        });
    }
    let toplevel = PathBuf::from(trimmed(&out.stdout));
    let toplevel = toplevel.canonicalize().map_err(io_err(&toplevel))?;
    let canonical_root = root.canonicalize().map_err(io_err(root))?;
    let relative = canonical_root
        .strip_prefix(&toplevel)
        .map_or_else(|_| PathBuf::new(), Path::to_path_buf);

    let commit = commit_of(&toplevel, rev)?;

    let dir = tempfile::Builder::new()
        .prefix("lid-base-")
        .tempdir()
        .map_err(io_err(&std::env::temp_dir()))?;

    extract(&toplevel, &commit, &relative, dir.path(), rev)?;
    // Discovery applies `.gitignore` only inside a git repository, as it
    // does at HEAD; the marker also stops it at the snapshot's top.
    let marker = dir.path().join(".git");
    std::fs::create_dir(&marker).map_err(io_err(&marker))?;
    let project = dir.path().join(relative);
    Ok((dir, project))
}

/// The commit `rev` names in the git repository holding `dir`, as a full
/// hash.
///
/// # Errors
/// [`GitError::NotFound`] without git, [`GitError::UnknownRevision`] when
/// `rev` names no commit there (or `dir` is in no repository).
pub fn commit_of(dir: &Path, rev: &str) -> Result<String, GitError> {
    // A revision starting with `-` would be read as an option.
    if rev.starts_with('-') {
        return Err(GitError::UnknownRevision {
            rev: rev.to_owned(),
            stderr: "a revision cannot start with `-`".to_owned(),
        });
    }
    let out = output(
        git(dir).args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ]),
        "git",
    )?;
    if !out.status.success() {
        let stderr = trimmed(&out.stderr);
        return Err(GitError::UnknownRevision {
            rev: rev.to_owned(),
            stderr: if stderr.is_empty() {
                "it does not name a commit".to_owned()
            } else {
                stderr
            },
        });
    }
    Ok(trimmed(&out.stdout))
}

/// Where git keeps the state of the checkout holding a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitDirs {
    /// The checkout's own git directory, which holds its `HEAD`.
    pub git_dir: PathBuf,
    /// The directory every worktree of the repository shares, which holds
    /// `refs/` and `packed-refs`.
    pub common_dir: PathBuf,
}

/// The [`GitDirs`] of the checkout holding `dir`, as absolute paths. In a
/// linked worktree, a submodule or a subdirectory of the work tree they
/// lie outside `dir`.
///
/// # Errors
/// [`GitError::NotFound`] without git, [`GitError::NotARepo`] when `dir`
/// is in no git repository (or git is older than 2.31).
pub fn git_dirs(dir: &Path) -> Result<GitDirs, GitError> {
    let out = output(
        git(dir).args([
            "rev-parse",
            "--path-format=absolute",
            "--git-dir",
            "--git-common-dir",
        ]),
        "git",
    )?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut lines = stdout.lines();
    match (out.status.success(), lines.next(), lines.next()) {
        (true, Some(git_dir), Some(common_dir)) => Ok(GitDirs {
            git_dir: PathBuf::from(git_dir),
            common_dir: PathBuf::from(common_dir),
        }),
        _ => Err(GitError::NotARepo {
            path: dir.to_path_buf(),
            stderr: trimmed(&out.stderr),
        }),
    }
}

/// Write the files of `commit` under `relative` into `dest` exactly as
/// stored. `git archive` would apply the tree's `export-ignore` and
/// `export-subst` attributes, so a base could lose its tests or have its
/// text rewritten.
fn extract(
    toplevel: &Path,
    commit: &str,
    relative: &Path,
    dest: &Path,
    rev: &str,
) -> Result<(), GitError> {
    let out = output(
        git(toplevel).args(["ls-tree", "-r", "-z", "--full-tree", commit]),
        "git",
    )?;
    if !out.status.success() {
        return Err(extract_error(
            rev,
            format!("git ls-tree: {}", trimmed(&out.stderr)),
        ));
    }
    let mut files = Vec::new();
    for record in out.stdout.split(|&b| b == 0).filter(|r| !r.is_empty()) {
        let entry = record.iter().position(|&b| b == b'\t').and_then(|tab| {
            let mut meta = record[..tab].split(|&b| b == b' ');
            Some((meta.next()?, meta.next()?, meta.next()?, &record[tab + 1..]))
        });
        let Some((mode, kind, oid, path)) = entry else {
            return Err(extract_error(
                rev,
                format!("unexpected git ls-tree line `{}`", trimmed(record)),
            ));
        };
        // Submodules have no content here, and discovery does not follow
        // symlinks; writing one could also lead later files out of `dest`.
        if kind != b"blob" || mode == b"120000" {
            continue;
        }
        let path = tree_path(path);
        if path.strip_prefix(relative).is_ok_and(wanted) || ancestor_ignore_file(&path, relative) {
            files.push((String::from_utf8_lossy(oid).into_owned(), path));
        }
    }
    write_blobs(toplevel, &files, dest, rev)
}

fn extract_error(rev: &str, stderr: String) -> GitError {
    GitError::Extract {
        rev: rev.to_owned(),
        stderr,
    }
}

#[cfg(unix)]
fn tree_path(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
fn tree_path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

/// A `.gitignore` or `.ignore` in a directory above the project, which
/// discovery at HEAD honours too.
fn ancestor_ignore_file(path: &Path, relative: &Path) -> bool {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    dir != relative && relative.starts_with(dir) && (name == ".gitignore" || name == ".ignore")
}

/// LID never reads hidden files, so leave them out: one that cannot be
/// created here (a fixture `.aws/` or `.zshenv`) must not fail the run.
/// Hidden directories go entirely; hidden files starting with `g` or `i`
/// stay, which keeps `.gitignore` and `.ignore` for discovery.
fn wanted(inner: &Path) -> bool {
    let mut components = inner.components().peekable();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return false;
        };
        let name = name.as_encoded_bytes();
        let last = components.peek().is_none();
        if name.first() == Some(&b'.') && !(last && matches!(name.get(1), Some(b'g' | b'i'))) {
            return false;
        }
    }
    true
}

/// Write each `(oid, path)` blob below `dest` with one `git cat-file --batch`.
fn write_blobs(
    toplevel: &Path,
    files: &[(String, PathBuf)],
    dest: &Path,
    rev: &str,
) -> Result<(), GitError> {
    if files.is_empty() {
        return Ok(());
    }
    let mut child = git(toplevel)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| GitError::NotFound {
            program: "git",
            source,
        })?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(extract_error(rev, "no pipes to git cat-file".to_owned()));
    };
    let mut oids = String::new();
    for (oid, _) in files {
        oids.push_str(oid);
        oids.push('\n');
    }
    // Written from another thread: git answers while it reads, and a full
    // stdout pipe would otherwise block both sides.
    let writer = std::thread::spawn(move || stdin.write_all(oids.as_bytes()));
    let mut reader = BufReader::new(stdout);
    let written = files
        .iter()
        .try_for_each(|(_, path)| write_blob(&mut reader, &dest.join(path), rev));
    drop(reader);
    let sent = writer.join();
    let out = child
        .wait_with_output()
        .map_err(|source| extract_error(rev, format!("waiting for git cat-file: {source}")))?;
    if !out.status.success() {
        return Err(extract_error(
            rev,
            format!("git cat-file: {}", trimmed(&out.stderr)),
        ));
    }
    written?;
    match sent {
        Ok(Ok(())) => Ok(()),
        Ok(Err(source)) => Err(extract_error(
            rev,
            format!("writing to git cat-file: {source}"),
        )),
        Err(_) => Err(extract_error(
            rev,
            "the thread writing to git cat-file panicked".to_owned(),
        )),
    }
}

/// Read one `<oid> blob <size>` answer of `git cat-file --batch` into `target`.
fn write_blob(reader: &mut impl BufRead, target: &Path, rev: &str) -> Result<(), GitError> {
    let read_error =
        |source: io::Error| extract_error(rev, format!("reading git cat-file: {source}"));
    let mut header = Vec::new();
    reader.read_until(b'\n', &mut header).map_err(read_error)?;
    let header = String::from_utf8_lossy(&header);
    let header = header.trim_end();
    let size = match header.split(' ').collect::<Vec<_>>()[..] {
        [_, "blob", size] => size.parse::<usize>().ok(),
        _ => None,
    };
    let Some(size) = size else {
        return Err(extract_error(
            rev,
            format!("git cat-file answered `{header}`"),
        ));
    };
    // The content and the newline that ends it.
    let mut body = vec![0; size + 1];
    reader.read_exact(&mut body).map_err(read_error)?;
    body.truncate(size);
    let io_err = |path: &Path| {
        let path = path.to_path_buf();
        move |source| GitError::Io { path, source }
    };
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(io_err(parent))?;
    }
    std::fs::write(target, body).map_err(io_err(target))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn have_git() -> bool {
        Command::new("git")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    fn run(dir: &Path, args: &[&str]) {
        // `git` clears the hook's GIT_DIR, so a test run from a hook cannot
        // touch the repository being pushed.
        let out = git(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            // A throwaway fixture repo: ignore the developer's git config.
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn git_ignores_a_repository_named_by_the_environment() {
        // In a git hook GIT_DIR names the hook's repository; the commands
        // must find the repository from their own directory instead.
        let cmd = git(Path::new("."));
        let cleared: Vec<_> = cmd
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(key, _)| key.to_string_lossy().into_owned())
            .collect();
        for var in REPO_ENV {
            assert!(cleared.iter().any(|k| k == var), "{var} not cleared");
        }
    }

    #[test]
    fn the_git_dirs_of_a_subdirectory_are_the_repository_s() {
        if !have_git() {
            eprintln!("git not on PATH; skipping");
            return;
        }
        let repo = tempfile::tempdir().unwrap();
        let top = repo.path().canonicalize().unwrap();
        let sub = top.join("proj");
        std::fs::create_dir_all(&sub).unwrap();
        run(&top, &["init", "-q"]);
        let dot_git = top.join(".git");
        assert_eq!(
            git_dirs(&sub).unwrap(),
            GitDirs {
                git_dir: dot_git.clone(),
                common_dir: dot_git
            }
        );
    }

    #[test]
    fn extracts_a_subdirectory_at_a_revision_without_touching_the_worktree() {
        if !have_git() {
            eprintln!("git not on PATH; skipping");
            return;
        }
        let repo = tempfile::tempdir().unwrap();
        let sub = repo.path().join("proj");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("a.txt"), "old").unwrap();
        run(repo.path(), &["init", "-q"]);
        run(repo.path(), &["add", "-A"]);
        run(repo.path(), &["commit", "-q", "-m", "one"]);
        std::fs::write(sub.join("a.txt"), "new").unwrap();

        let (_dir, project) = project_at(&sub, "HEAD").unwrap();
        assert_eq!(
            std::fs::read_to_string(project.join("a.txt")).unwrap(),
            "old"
        );
        assert_eq!(std::fs::read_to_string(sub.join("a.txt")).unwrap(), "new");
    }

    #[test]
    fn export_attributes_do_not_change_the_snapshot() {
        if !have_git() {
            eprintln!("git not on PATH; skipping");
            return;
        }
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join("tests")).unwrap();
        std::fs::write(
            repo.path().join(".gitattributes"),
            "/tests export-ignore\nkeep.txt export-subst\n",
        )
        .unwrap();
        std::fs::write(repo.path().join("tests/a_test.rs"), "// @spec A-001\n").unwrap();
        std::fs::write(repo.path().join("keep.txt"), "$Format:%H$\n").unwrap();
        run(repo.path(), &["init", "-q"]);
        run(repo.path(), &["add", "-A"]);
        run(repo.path(), &["commit", "-q", "-m", "one"]);

        let (_dir, project) = project_at(repo.path(), "HEAD").unwrap();
        assert_eq!(
            std::fs::read_to_string(project.join("tests/a_test.rs")).unwrap(),
            "// @spec A-001\n"
        );
        assert_eq!(
            std::fs::read_to_string(project.join("keep.txt")).unwrap(),
            "$Format:%H$\n"
        );
    }

    #[test]
    fn unknown_revision_and_non_repo_are_errors() {
        if !have_git() {
            eprintln!("git not on PATH; skipping");
            return;
        }
        let plain = tempfile::tempdir().unwrap();
        assert!(matches!(
            project_at(plain.path(), "HEAD"),
            Err(GitError::NotARepo { .. })
        ));
        run(plain.path(), &["init", "-q"]);
        assert!(matches!(
            project_at(plain.path(), "no-such-ref"),
            Err(GitError::UnknownRevision { .. })
        ));
        assert!(matches!(
            project_at(plain.path(), "--all"),
            Err(GitError::UnknownRevision { .. })
        ));
    }

    #[test]
    fn hidden_files_are_left_out_relative_to_the_project() {
        if !have_git() {
            eprintln!("git not on PATH; skipping");
            return;
        }
        let repo = tempfile::tempdir().unwrap();
        // Under a hidden directory of the repository, so only the project's
        // own path components may decide what is hidden.
        let sub = repo.path().join(".foo/proj");
        for file in [
            ".zshenv",
            "sub/.aws/config",
            ".github/ci.yml",
            ".gitignore",
            ".ignore",
            "a.rs",
        ] {
            let path = sub.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        run(repo.path(), &["init", "-q"]);
        run(repo.path(), &["add", "-A"]);
        run(repo.path(), &["commit", "-q", "-m", "one"]);

        let (_dir, project) = project_at(&sub, "HEAD").unwrap();
        for absent in [".zshenv", "sub/.aws", ".github"] {
            assert!(!project.join(absent).exists(), "{absent} was extracted");
        }
        for present in [".gitignore", ".ignore", "a.rs"] {
            assert!(project.join(present).is_file(), "{present} is missing");
        }
    }
}
