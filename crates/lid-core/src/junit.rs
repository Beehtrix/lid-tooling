//! JUnit XML test results, as test runners write them for CI.
//!
//! Only what [`crate::proven`] needs is read: each `<testcase>`, its `name`,
//! `classname` and `file` attributes, and whether it failed, was skipped or
//! passed. Suites may nest and a run may span several files. This is a
//! scanner for the shape test runners emit, not a general XML parser.

use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

/// How one test case ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed,
    Skipped,
}

/// One `<testcase>` of a JUnit report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestCase {
    pub name: String,
    pub classname: Option<String>,
    /// The `file` attribute, as the runner wrote it.
    pub file: Option<String>,
    pub outcome: Outcome,
}

/// Why test results could not be read.
#[derive(Debug, thiserror::Error)]
pub enum JunitError {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{}: not a JUnit XML report (no <testcase> elements)", path.display())]
    NotJunit { path: PathBuf },
    #[error("invalid results pattern `{pattern}`: {message}")]
    Pattern { pattern: String, message: String },
    #[error("cannot search for the results pattern `{pattern}`: {message}")]
    Walk { pattern: String, message: String },
    #[error("no file matches the results pattern `{pattern}`")]
    NoMatch { pattern: String },
}

#[allow(clippy::expect_used)] // literal patterns
static COMMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<!--.*?-->").expect("comment regex"));
#[allow(clippy::expect_used)]
static TESTCASE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<testcase\b((?:[^>"']|"[^"]*"|'[^']*')*?)(/?)>"#).expect("testcase regex")
});
#[allow(clippy::expect_used)]
static ATTR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"([A-Za-z_][\w:.-]*)\s*=\s*(?:"([^"]*)"|'([^']*)')"#).expect("attribute regex")
});
#[allow(clippy::expect_used)]
static FAILED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<(?:failure|error)\b").expect("failure regex"));
#[allow(clippy::expect_used)]
static SKIPPED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<skipped\b").expect("skip regex"));

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Every test case in one JUnit XML document, in document order. `None`
/// when the text holds no `<testcase>` element.
#[must_use]
pub fn parse(xml: &str) -> Option<Vec<TestCase>> {
    let xml = COMMENT.replace_all(xml, "");
    let mut cases = Vec::new();
    for m in TESTCASE.captures_iter(&xml) {
        let (Some(whole), Some(attrs)) = (m.get(0), m.get(1)) else {
            continue;
        };
        let self_closing = m.get(2).is_some_and(|s| !s.as_str().is_empty());
        let body = if self_closing {
            ""
        } else {
            let rest = &xml[whole.end()..];
            rest.find("</testcase>").map_or(rest, |end| &rest[..end])
        };
        let mut name = None;
        let mut classname = None;
        let mut file = None;
        for a in ATTR.captures_iter(attrs.as_str()) {
            let value = a.get(2).or_else(|| a.get(3)).map_or("", |v| v.as_str());
            let slot = match &a[1] {
                "name" => &mut name,
                "classname" => &mut classname,
                "file" => &mut file,
                _ => continue,
            };
            *slot = Some(unescape(value));
        }
        let outcome = if FAILED.is_match(body) {
            Outcome::Failed
        } else if SKIPPED.is_match(body) {
            Outcome::Skipped
        } else {
            Outcome::Passed
        };
        cases.push(TestCase {
            name: name.unwrap_or_default(),
            classname,
            file,
            outcome,
        });
    }
    (!cases.is_empty()).then_some(cases)
}

/// Read and parse every file in `files`.
///
/// # Errors
/// A file that cannot be read, or that holds no test case.
pub fn read_results(files: &[PathBuf]) -> Result<Vec<TestCase>, JunitError> {
    let mut out = Vec::new();
    for path in files {
        let bytes = std::fs::read(path).map_err(|source| JunitError::Io {
            path: path.clone(),
            source,
        })?;
        let text = String::from_utf8_lossy(&bytes);
        let cases = parse(&text).ok_or_else(|| JunitError::NotJunit { path: path.clone() })?;
        out.extend(cases);
    }
    Ok(out)
}

/// Directories a results glob skips unless it names them.
const PRUNED_DIRS: [&str; 2] = [".git", "node_modules"];

/// Whether `s` holds a glob character: [`expand`] reads a pattern's
/// components before the first that does literally.
#[must_use]
pub fn is_glob(s: &str) -> bool {
    s.contains(['*', '?', '[', '{'])
}

/// The files `pattern` names, relative to `base` unless absolute. A pattern
/// without glob characters names one file; `*` matches within a path
/// component and `**` across them. Hidden and ignored files are searched
/// too: results usually live under an ignored build directory. Symbolic
/// links are followed. A glob does not descend into `.git` or
/// `node_modules` unless it names them.
///
/// # Errors
/// An invalid pattern, one that matches no file, or a directory the search
/// cannot read.
pub fn expand(base: &Path, pattern: &str) -> Result<Vec<PathBuf>, JunitError> {
    let pattern_path = Path::new(pattern);
    let full = if pattern_path.is_absolute() {
        pattern_path.to_path_buf()
    } else {
        base.join(pattern_path)
    };
    if !is_glob(pattern) {
        return if full.is_file() {
            Ok(vec![full])
        } else {
            Err(JunitError::NoMatch {
                pattern: pattern.to_owned(),
            })
        };
    }
    // Walk from the deepest directory the pattern names with no glob in it,
    // and match only the rest of the pattern, relative to that directory: the
    // base may itself hold glob characters, and `.` components never appear
    // in walked paths.
    let mut walk_root = if pattern_path.is_absolute() {
        PathBuf::new()
    } else {
        base.to_path_buf()
    };
    let mut rest = Vec::new();
    for c in pattern_path.components() {
        if c == Component::CurDir {
            continue;
        }
        let part = c.as_os_str().to_string_lossy();
        if rest.is_empty() && !is_glob(&part) {
            walk_root.push(c);
        } else {
            rest.push(part.into_owned());
        }
    }
    let glob = globset::GlobBuilder::new(&rest.join("/"))
        .literal_separator(true)
        .build()
        .map_err(|e| JunitError::Pattern {
            pattern: pattern.to_owned(),
            message: e.kind().to_string(),
        })?
        .compile_matcher();
    if !walk_root.is_dir() {
        return Err(JunitError::NoMatch {
            pattern: pattern.to_owned(),
        });
    }
    // `.git` and `node_modules` hold no results of this project's run and
    // can be large: they are searched only when the pattern names them.
    let pruned: Vec<&str> = PRUNED_DIRS
        .into_iter()
        .filter(|d| !full.components().any(|c| c.as_os_str() == *d))
        .collect();
    let mut files = Vec::new();
    for entry in ignore::WalkBuilder::new(&walk_root)
        .standard_filters(false)
        .follow_links(true)
        .filter_entry(move |e| {
            !(e.file_type().is_some_and(|t| t.is_dir())
                && pruned.iter().any(|d| e.file_name() == *d))
        })
        .build()
    {
        // A directory the walk cannot read may hold results; leaving them out
        // would hide their failures. A dangling symlink or a symlink loop
        // hides nothing, so it is skipped.
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) if is_dangling_or_loop(&e) => continue,
            Err(e) => {
                return Err(JunitError::Walk {
                    pattern: pattern.to_owned(),
                    message: e.to_string(),
                });
            }
        };
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let path = entry.into_path();
        let matched = path
            .strip_prefix(&walk_root)
            .is_ok_and(|r| glob.is_match(r.to_string_lossy().replace('\\', "/")));
        if matched {
            files.push(path);
        }
    }
    files.sort();
    if files.is_empty() {
        return Err(JunitError::NoMatch {
            pattern: pattern.to_owned(),
        });
    }
    Ok(files)
}

fn is_dangling_or_loop(e: &ignore::Error) -> bool {
    match e {
        ignore::Error::Loop { .. } => true,
        ignore::Error::WithPath { err, .. }
        | ignore::Error::WithDepth { err, .. }
        | ignore::Error::WithLineNumber { err, .. } => is_dangling_or_loop(err),
        _ => e
            .io_error()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn pytest_style_cases_carry_their_file() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<testsuites><testsuite name="pytest" tests="2">
  <testcase classname="tests.test_auth" name="test_login" file="tests/test_auth.py" line="3" time="0.01"/>
  <testcase classname="tests.test_auth" name="test_logout" file="tests/test_auth.py" time="0.01">
    <system-out>ok</system-out>
  </testcase>
</testsuite></testsuites>"#;
        let cases = parse(xml).unwrap();
        assert_eq!(cases.len(), 2);
        assert_eq!(cases[0].name, "test_login");
        assert_eq!(cases[0].file.as_deref(), Some("tests/test_auth.py"));
        assert_eq!(cases[0].classname.as_deref(), Some("tests.test_auth"));
        assert!(cases.iter().all(|c| c.outcome == Outcome::Passed));
    }

    #[test]
    fn surefire_style_cases_have_only_a_classname() {
        let xml = r#"<testsuite name="com.example.AuthTest">
<testcase name="logsIn" classname="com.example.AuthTest" time="0.2"/>
</testsuite>"#;
        let cases = parse(xml).unwrap();
        assert_eq!(cases[0].classname.as_deref(), Some("com.example.AuthTest"));
        assert_eq!(cases[0].file, None);
    }

    #[test]
    fn failure_error_and_skipped_bodies_set_the_outcome() {
        let xml = r#"<testsuite>
<testcase name="a"><failure message="boom">trace</failure></testcase>
<testcase name="b"><error type="Panic"/></testcase>
<testcase name="c"><skipped/></testcase>
<testcase name="d"></testcase>
<testcase name="e"><skipped message="x"/><failure/></testcase>
</testsuite>"#;
        let got: Vec<_> = parse(xml)
            .unwrap()
            .into_iter()
            .map(|c| (c.name, c.outcome))
            .collect();
        assert_eq!(
            got,
            [
                ("a".to_owned(), Outcome::Failed),
                ("b".to_owned(), Outcome::Failed),
                ("c".to_owned(), Outcome::Skipped),
                ("d".to_owned(), Outcome::Passed),
                ("e".to_owned(), Outcome::Failed),
            ]
        );
    }

    #[test]
    fn nested_suites_are_flattened() {
        let xml = r#"<testsuites>
<testsuite name="outer"><testsuite name="inner">
<testcase name="one"/></testsuite>
<testcase name="two"><skipped/></testcase></testsuite>
<!-- <testcase name="commented-out"/> -->
</testsuites>"#;
        let names: Vec<_> = parse(xml).unwrap().into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["one", "two"]);
    }

    #[test]
    fn attribute_values_are_unescaped() {
        let xml = r#"<testcase name="a &lt;b&gt; &amp;&amp; &quot;c&quot; &apos;d&apos; &amp;lt;" classname='x.y' file="t&amp;u.py"/>"#;
        let c = &parse(xml).unwrap()[0];
        assert_eq!(c.name, r#"a <b> && "c" 'd' &lt;"#);
        assert_eq!(c.classname.as_deref(), Some("x.y"));
        assert_eq!(c.file.as_deref(), Some("t&u.py"));
    }

    #[test]
    fn a_greater_than_sign_in_a_quoted_value_does_not_end_the_tag() {
        let c = &parse(r#"<testcase name="a > b" file="f.py"/>"#).unwrap()[0];
        assert_eq!(c.name, "a > b");
        assert_eq!(c.file.as_deref(), Some("f.py"));
    }

    #[test]
    fn text_without_testcases_is_not_junit() {
        assert_eq!(parse("not xml at all"), None);
        assert_eq!(parse("<testsuites><testcases/></testsuites>"), None);
    }

    #[test]
    fn several_files_are_read_and_a_bad_one_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.xml");
        let b = dir.path().join("b.xml");
        let bad = dir.path().join("bad.xml");
        std::fs::write(&a, r#"<testcase name="one"/>"#).unwrap();
        std::fs::write(&b, r#"<testcase name="two"/>"#).unwrap();
        std::fs::write(&bad, "{}").unwrap();
        let cases = read_results(&[a.clone(), b]).unwrap();
        assert_eq!(cases.len(), 2);
        let err = read_results(&[a, bad]).unwrap_err();
        assert!(matches!(err, JunitError::NotJunit { .. }), "{err}");
    }

    #[test]
    fn expand_matches_single_and_double_stars() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for p in ["r/a.xml", "r/sub/b.xml", "r/sub/deep/c.xml", "r/x.txt"] {
            let path = root.join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let rel = |v: Vec<PathBuf>| -> Vec<String> {
            v.into_iter()
                .map(|p| {
                    p.strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/")
                })
                .collect()
        };
        assert_eq!(rel(expand(root, "r/*.xml").unwrap()), ["r/a.xml"]);
        assert_eq!(
            rel(expand(root, "r/**/*.xml").unwrap()),
            ["r/a.xml", "r/sub/b.xml", "r/sub/deep/c.xml"]
        );
        assert_eq!(rel(expand(root, "r/x.txt").unwrap()), ["r/x.txt"]);
        assert!(matches!(
            expand(root, "r/*.json"),
            Err(JunitError::NoMatch { .. })
        ));
        assert!(matches!(
            expand(root, "r/missing.xml"),
            Err(JunitError::NoMatch { .. })
        ));
    }
    #[test]
    fn expand_ignores_a_dot_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("r")).unwrap();
        std::fs::write(root.join("r/a.xml"), "").unwrap();
        assert_eq!(expand(root, "r/*.xml").unwrap().len(), 1);
        assert_eq!(expand(root, "./r/a.xml").unwrap().len(), 1);
        assert_eq!(expand(root, "./r/*.xml").unwrap().len(), 1);
    }

    #[test]
    fn expand_works_under_a_base_with_glob_characters() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("p[1]");
        std::fs::create_dir_all(root.join("r")).unwrap();
        std::fs::write(root.join("r/a.xml"), "").unwrap();
        assert_eq!(expand(&root, "r/*.xml").unwrap(), [root.join("r/a.xml")]);
    }

    #[cfg(unix)]
    #[test]
    fn expand_follows_symlinked_results() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("r")).unwrap();
        std::fs::write(root.join("real.xml"), "").unwrap();
        std::os::unix::fs::symlink(root.join("real.xml"), root.join("r/a.xml")).unwrap();
        assert_eq!(expand(root, "r/a.xml").unwrap().len(), 1);
        assert_eq!(expand(root, "r/*.xml").unwrap(), [root.join("r/a.xml")]);
    }

    #[cfg(unix)]
    #[test]
    fn expand_skips_a_dangling_symlink_and_a_symlink_loop() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("r/.venv/bin")).unwrap();
        std::fs::write(root.join("r/a.xml"), "").unwrap();
        std::os::unix::fs::symlink(root.join("gone"), root.join("r/.venv/bin/python")).unwrap();
        std::os::unix::fs::symlink(root.join("r"), root.join("r/.venv/loop")).unwrap();
        assert_eq!(expand(root, "r/**/*.xml").unwrap(), [root.join("r/a.xml")]);
    }

    #[cfg(unix)]
    #[test]
    fn expand_reports_a_directory_it_cannot_read() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for p in ["r/ok/a.xml", "r/locked/b.xml"] {
            let path = root.join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let locked = root.join("r/locked");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&locked).is_ok() {
            // Running as root: permissions do not lock anything out.
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }
        let got = expand(root, "r/**/*.xml");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(got, Err(JunitError::Walk { .. })), "{got:?}");
    }

    #[test]
    fn expand_skips_git_and_node_modules_unless_the_pattern_names_them() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for p in [
            "target/a.xml",
            ".git/b.xml",
            "web/node_modules/pkg/c.xml",
            ".cache/d.xml",
        ] {
            let path = root.join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let rel = |v: Vec<PathBuf>| -> Vec<String> {
            v.into_iter()
                .map(|p| {
                    p.strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/")
                })
                .collect()
        };
        assert_eq!(
            rel(expand(root, "**/*.xml").unwrap()),
            [".cache/d.xml", "target/a.xml"]
        );
        assert_eq!(
            rel(expand(root, "web/node_modules/**/*.xml").unwrap()),
            ["web/node_modules/pkg/c.xml"]
        );
        assert_eq!(rel(expand(root, ".git/*.xml").unwrap()), [".git/b.xml"]);
    }
}
