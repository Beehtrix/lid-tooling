//! The finding shape every surface is reduced to before comparison.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// `(check, severity, root-relative path, line)`.
pub type Norm = (String, String, Option<String>, Option<usize>);

/// Findings as a multiset, so a duplicated finding is not hidden.
pub type Bag = BTreeMap<Norm, usize>;

pub fn bag(items: impl IntoIterator<Item = Norm>) -> Bag {
    let mut out = Bag::new();
    for n in items {
        *out.entry(n).or_default() += 1;
    }
    out
}

pub fn only(b: &Bag, checks: &[&str]) -> Bag {
    b.iter()
        .filter(|((c, ..), _)| checks.contains(&c.as_str()))
        .map(|(k, v)| (k.clone(), *v))
        .collect()
}

pub fn without_lines(b: &Bag) -> Bag {
    bag(b.iter().flat_map(|((c, s, p, _), n)| {
        std::iter::repeat_n((c.clone(), s.clone(), p.clone(), None), *n)
    }))
}

/// Make `path` relative to `root`, trying the path as given and canonical,
/// since macOS temp dirs live under `/var`, a symlink to `/private/var`.
/// On Windows the canonical root is verbatim (`\\?\C:\...`) while a path
/// read back from a `file:///C:/...` URI is not, and `strip_prefix` compares
/// the prefix kinds, so the canonical root without `\\?\` is tried too.
pub fn rel(root: &Path, path: &str) -> String {
    let p = Path::new(path);
    let canon_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let plain_root = without_verbatim(&canon_root);
    for base in [
        Some(root),
        Some(canon_root.as_path()),
        plain_root.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(r) = p.strip_prefix(base) {
            return r.to_string_lossy().replace('\\', "/");
        }
    }
    path.to_owned()
}

/// `path` without a leading verbatim-disk prefix (`\\?\C:\x` is `C:\x`), or
/// `None` when it has none. A verbatim UNC path (`\\?\UNC\...`) is left
/// alone: its plain spelling (`\\server\...`) is not a suffix of it.
fn without_verbatim(path: &Path) -> Option<PathBuf> {
    let rest = path.to_str()?.strip_prefix(r"\\?\")?;
    (!rest.starts_with(r"UNC\")).then(|| PathBuf::from(rest))
}

/// A readable diff of two bags: entries only in `left`, then only in `right`.
pub fn diff(left_name: &str, left: &Bag, right_name: &str, right: &Bag) -> String {
    let mut out = String::new();
    for (k, n) in left {
        let m = right.get(k).copied().unwrap_or(0);
        if *n > m {
            let _ = writeln!(out, "  only in {left_name} (x{}): {k:?}", n - m);
        }
    }
    for (k, n) in right {
        let m = left.get(k).copied().unwrap_or(0);
        if *n > m {
            let _ = writeln!(out, "  only in {right_name} (x{}): {k:?}", n - m);
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_verbatim_disk_prefix_is_dropped() {
        assert_eq!(
            without_verbatim(Path::new(r"\\?\C:\work\p")),
            Some(PathBuf::from(r"C:\work\p"))
        );
        assert_eq!(without_verbatim(Path::new(r"\\?\UNC\server\share")), None);
        assert_eq!(without_verbatim(Path::new("/tmp/p")), None);
    }

    /// A path read back from lid-lsp's `file:///C:/...` URIs, against the
    /// canonical (verbatim) root the LSP driver uses.
    #[cfg(windows)]
    #[test]
    fn rel_strips_a_verbatim_root() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let plain = root.display().to_string();
        let p = format!(
            "{}/docs/a.md",
            plain.trim_start_matches(r"\\?\").replace('\\', "/")
        );
        assert_eq!(rel(&root, &p), "docs/a.md");
    }
}
