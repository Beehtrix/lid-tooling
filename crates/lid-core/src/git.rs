//! Read a project as it was at an earlier git revision.
//!
//! [`project_at`] extracts the tree of a commit into a temporary directory
//! with `git archive | tar -x`, so the user's repository, index and worktrees
//! are never touched. The `lost-links` comparison loads the base project
//! from there.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use thiserror::Error;

/// Why a revision's tree could not be extracted.
#[derive(Debug, Error)]
pub enum GitError {
    /// `git` (or `tar`) could not be started.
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
    /// `git archive` or `tar` failed.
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
pub fn project_at(root: &Path, rev: &str) -> Result<(tempfile::TempDir, PathBuf), GitError> {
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

/// `git archive COMMIT [-- RELATIVE] | tar -x -C DEST`.
fn extract(
    toplevel: &Path,
    commit: &str,
    relative: &Path,
    dest: &Path,
    rev: &str,
) -> Result<(), GitError> {
    let mut archive = git(toplevel);
    archive.args(["archive", "--format=tar", commit, "--"]);
    if relative.as_os_str().is_empty() {
        archive.arg(".");
    } else {
        archive.arg(relative);
    }
    // LID never reads hidden files, so leave them out: one that cannot be
    // created here (a fixture `.aws/` or `.zshenv`) must not fail the run.
    // `.gitignore` and `.ignore` are kept, since discovery honours them.
    archive.args([":(exclude,glob)**/.*/**", ":(exclude,glob)**/.[!gi]*"]);
    let mut archive = archive
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| GitError::NotFound {
            program: "git",
            source,
        })?;
    let Some(tar_input) = archive.stdout.take() else {
        let _ = archive.kill();
        let _ = archive.wait();
        return Err(GitError::Extract {
            rev: rev.to_owned(),
            stderr: "no output from git archive".to_owned(),
        });
    };
    let tar = Command::new("tar")
        .arg("-x")
        .arg("-C")
        .arg(dest)
        .stdin(Stdio::from(tar_input))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let tar = match tar {
        Ok(t) => t,
        Err(source) => {
            let _ = archive.kill();
            let _ = archive.wait();
            return Err(GitError::NotFound {
                program: "tar",
                source,
            });
        }
    };
    let tar_out = tar
        .wait_with_output()
        .map_err(|source| GitError::NotFound {
            program: "tar",
            source,
        })?;
    let archive_out = archive
        .wait_with_output()
        .map_err(|source| GitError::NotFound {
            program: "git",
            source,
        })?;
    if !archive_out.status.success() {
        return Err(GitError::Extract {
            rev: rev.to_owned(),
            stderr: format!("git archive: {}", trimmed(&archive_out.stderr)),
        });
    }
    if !tar_out.status.success() {
        return Err(GitError::Extract {
            rev: rev.to_owned(),
            stderr: format!("tar: {}", trimmed(&tar_out.stderr)),
        });
    }
    Ok(())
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
}
