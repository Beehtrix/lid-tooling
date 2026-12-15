//! Coverage proven by the test runner.
//!
//! `coverage` accepts a spec once a test file cites it; the test may still be
//! skipped, never run, or failing. Given the runner's JUnit results, this
//! joins each implemented spec's test citations to the test cases recorded
//! for those files: a failing case is an error, no result (or only skipped
//! ones) a warning, and a passing one proves the spec.
//!
//! A citation is joined to its own test where it can be: the test name on
//! the header of the test under it (`fn`,
//! `def`, `func`, `fun` or `void` NAME, or `it("…")` / `test("…")`), and the
//! file's cases whose name is that name, ends with it (`tests::NAME`,
//! `Class.NAME`, `describe NAME`), or adds parameters (`NAME[1]`, `NAME()`,
//! `NAME/sub`). When no case names the test, every case of the file counts,
//! and a failure says it was matched by file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::LidRepo;
use crate::checks::{Category, CheckId, Finding, Location, Severity};
use crate::junit::{Outcome, TestCase};
use crate::model::{CitationKind, SpecStatus};

fn normalize(p: &str) -> String {
    let p = p.replace('\\', "/");
    let mut s = p.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s.to_owned()
}

/// `whole` ends with `part` at a `/` boundary (or equals it).
fn path_suffix(whole: &str, part: &str) -> bool {
    !part.is_empty()
        && (whole == part
            || whole
                .strip_suffix(part)
                .is_some_and(|head| head.ends_with('/')))
}

/// What a JUnit case says about its test file, normalised once per case
/// rather than once per citation it is compared with.
enum CaseFile {
    /// The `file` attribute, when not empty.
    File(String),
    /// Each leading run of the `classname`'s segments (split at `.`, `::`
    /// and `$`) as a path. The classname may name a class inside the file
    /// (a nested Java class, a pytest test class), so any leading run of its
    /// segments may be the file. A cargo-nextest binary ID (`CRATE::BIN`)
    /// adds the integration test path it names, `CRATE/tests/BIN`.
    Class(Vec<String>),
    /// Neither: the case reports on no file.
    Unknown,
}

impl CaseFile {
    fn of(case: &TestCase) -> Self {
        if let Some(file) = case.file.as_deref().filter(|f| !f.is_empty()) {
            Self::File(normalize(file))
        } else if let Some(class) = &case.classname {
            let nextest = class
                .split_once("::")
                .filter(|(krate, bin)| {
                    !bin.contains("::")
                        && ![*krate, *bin]
                            .iter()
                            .any(|p| p.is_empty() || p.contains(['.', '/', '$']))
                })
                .map(|(krate, bin)| format!("{krate}/tests/{bin}"));
            let class = class.replace("::", ".").replace('$', ".");
            let segments: Vec<&str> = class.split('.').filter(|s| !s.is_empty()).collect();
            Self::Class(
                (1..=segments.len())
                    .map(|n| segments[..n].join("/"))
                    .chain(nextest)
                    .collect(),
            )
        } else {
            Self::Unknown
        }
    }

    /// Whether the case reports on the test file at root-relative `rel`.
    fn belongs_to(&self, rel: &str) -> bool {
        match self {
            // A runner may write the path relative to a subdirectory, or absolute.
            Self::File(file) => path_suffix(rel, file) || path_suffix(file, rel),
            Self::Class(runs) => {
                let stem = Path::new(rel).with_extension("");
                let stem = stem.to_string_lossy().replace('\\', "/");
                runs.iter().any(|run| path_suffix(&stem, run))
            }
            Self::Unknown => false,
        }
    }
}

static TEST_NAME: LazyLock<Regex> = LazyLock::new(|| {
    #[allow(clippy::expect_used)] // constant pattern
    Regex::new(
        r#"\b(?:fn|def|func|fun)\s+([A-Za-z_][A-Za-z0-9_]*)|\bvoid\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(|\b(?:it|test|specify)\s*\(\s*["'`]([^"'`]+)["'`]"#,
    )
    .expect("valid regex")
});

static GROUP: LazyLock<Regex> = LazyLock::new(|| {
    #[allow(clippy::expect_used)] // constant pattern
    Regex::new(r"^\s*(?:(?:pub(?:\([^)]*\))?\s+)?(?:mod|impl|class|struct|object|trait)\b|(?:describe|context|suite)\s*[.(])")
        .expect("valid regex")
});

/// The name of the test a citation sits above: the test header on the
/// citation's own line or, past attributes and decorators, on the first
/// line under it. A group (`describe(`, `mod`, `class`, …) names no single
/// test, so the whole file counts for it.
fn test_name(block: &[&str]) -> Option<String> {
    let name = |l: &str| {
        let c = TEST_NAME.captures(l)?;
        c.iter()
            .skip(1)
            .flatten()
            .next()
            .map(|m| m.as_str().to_owned())
    };
    if let Some(n) = block.first().and_then(|l| name(l)) {
        return Some(n);
    }
    let header = block
        .iter()
        .skip(1)
        .map(|l| l.trim())
        .find(|l| !l.is_empty() && !l.starts_with("#[") && !l.starts_with('@'))?;
    if GROUP.is_match(header) {
        return None;
    }
    name(header)
}

/// Whether a JUnit case name (or its part before parameters) reports on the
/// test called `test`.
fn names_test(base: &str, test: &str) -> bool {
    base.strip_prefix(test)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        || base
            .strip_suffix(test)
            .is_some_and(|head| head.ends_with([':', '.', ' ', '/']))
}

/// One test citation: its root-relative file, and the name of the test
/// under it when one can be read.
struct Cited {
    rel: String,
    test: Option<String>,
}

/// The lines `test_name` reads for the citation on 1-based `line`: that
/// line and those under it through the first that is not blank, an
/// attribute or a decorator, stopping before another citation.
fn header<'a>(lines: &[&'a str], line: usize, cited: &BTreeSet<usize>) -> Vec<&'a str> {
    let Some(start) = line.checked_sub(1).filter(|&i| i < lines.len()) else {
        return Vec::new();
    };
    let mut out = vec![lines[start]];
    for (i, &l) in lines.iter().enumerate().skip(start + 1) {
        if cited.contains(&(i + 1)) {
            break;
        }
        out.push(l);
        let t = l.trim();
        if !t.is_empty() && !t.starts_with("#[") && !t.starts_with('@') {
            break;
        }
    }
    out
}

/// Every test citation, by spec, each file read and split once. Citations
/// stacked on consecutive comment lines above one test all name that test.
fn cited_tests(repo: &LidRepo) -> BTreeMap<&crate::model::SpecId, Vec<Cited>> {
    let mut texts: BTreeMap<&Path, String> = BTreeMap::new();
    // Each file's citation lines, where a test header stops.
    let mut cited_lines: BTreeMap<&Path, BTreeSet<usize>> = BTreeMap::new();
    for c in &repo.citations {
        cited_lines.entry(&c.file).or_default().insert(c.line);
    }
    let test_cites: Vec<_> = repo
        .citations
        .iter()
        .filter(|c| c.kind == CitationKind::Test)
        .collect();
    for c in &test_cites {
        // A file that cannot be read gives no test name: its citation is
        // joined by file.
        texts.entry(&c.file).or_insert_with(|| {
            let rel = c.file.strip_prefix(&repo.root).unwrap_or(&c.file);
            std::fs::read_to_string(repo.root.join(rel)).unwrap_or_default()
        });
    }
    let lines: BTreeMap<&Path, Vec<&str>> = texts
        .iter()
        .map(|(&f, t)| (f, t.lines().collect()))
        .collect();
    let mut out: BTreeMap<&crate::model::SpecId, Vec<Cited>> = BTreeMap::new();
    for c in test_cites {
        let rel = c.file.strip_prefix(&repo.root).unwrap_or(&c.file);
        let lines = &lines[c.file.as_path()];
        let mut line = c.line;
        // Only a citation line that holds no test of its own stacks onto the
        // next one; a one-line test with a trailing citation is its own test.
        while lines
            .get(line.wrapping_sub(1))
            .is_some_and(|here| !TEST_NAME.is_match(here))
            && lines.get(line).is_some_and(|next| next.contains("@spec"))
        {
            line += 1;
        }
        out.entry(&c.id).or_default().push(Cited {
            rel: normalize(&rel.to_string_lossy()),
            test: test_name(&header(lines, line, &cited_lines[c.file.as_path()])),
        });
    }
    out
}

/// The cases in `in_file` that report on `test`. Of those whose name names
/// it, the ones with the shortest name, so `logs in` is not also matched by
/// a sibling `user logs in`; parameterised runs share one length. A longer
/// match under a prefix that does not extend a shortest one's (`admin saves`
/// beside `user saves`, `bb::works` beside `a::works`) is a namesake in
/// another group, which may be the cited test, so it counts too.
fn cases_naming<'a>(in_file: &[&'a TestCase], test: &str) -> Vec<&'a TestCase> {
    let base = |n: &'a str| n.split(['[', '(']).next().unwrap_or_default().trim_end();
    // What a case name holds before `test`: `` when it starts with it.
    let prefix = |n: &'a str| {
        [n, base(n)]
            .into_iter()
            .find_map(|n| n.strip_suffix(test))
            .filter(|h| h.is_empty() || h.ends_with([':', '.', ' ', '/']))
            .unwrap_or_default()
    };
    let named: Vec<&TestCase> = in_file
        .iter()
        .copied()
        .filter(|c| names_test(&c.name, test) || names_test(base(&c.name), test))
        .collect();
    let shortest = named.iter().map(|c| base(&c.name).len()).min();
    let closest: Vec<&str> = named
        .iter()
        .filter(|c| Some(base(&c.name).len()) == shortest)
        .map(|c| prefix(&c.name))
        .collect();
    named
        .into_iter()
        .filter(|c| {
            Some(base(&c.name).len()) == shortest
                || !closest.iter().any(|p| prefix(&c.name).starts_with(p))
        })
        .collect()
}

/// The `proven-coverage` findings for `repo` given the test `cases` a run
/// reported. Specs no test cites are left to `coverage`.
#[must_use]
pub fn proven_coverage(repo: &LidRepo, cases: &[TestCase]) -> Vec<Finding> {
    let mut findings = Vec::new();
    let all_cited = cited_tests(repo);
    let keyed: Vec<(CaseFile, &TestCase)> = cases.iter().map(|c| (CaseFile::of(c), c)).collect();
    // The cases of each cited test file, computed once per file: a file
    // cited by many specs is matched against the results only once.
    let mut cases_of_file: BTreeMap<&str, Vec<&TestCase>> = BTreeMap::new();
    for c in all_cited.values().flatten() {
        cases_of_file.entry(c.rel.as_str()).or_insert_with(|| {
            keyed
                .iter()
                .filter(|(key, _)| key.belongs_to(&c.rel))
                .map(|(_, case)| *case)
                .collect()
        });
    }
    for file in &repo.specs {
        for spec in &file.specs {
            if spec.status != SpecStatus::Implemented {
                continue;
            }
            let Some(cited) = all_cited.get(&spec.id) else {
                continue;
            };
            let test_files: BTreeSet<&str> = cited.iter().map(|c| c.rel.as_str()).collect();
            let mut failed = None;
            let mut passed = false;
            let mut skipped = false;
            for c in cited {
                let in_file = cases_of_file
                    .get(c.rel.as_str())
                    .map_or(&[][..], Vec::as_slice);
                let by_name = c
                    .test
                    .as_deref()
                    .map(|t| cases_naming(in_file, t))
                    .unwrap_or_default();
                let by_file = by_name.is_empty();
                for &case in if by_file { in_file } else { by_name.as_slice() } {
                    match case.outcome {
                        Outcome::Failed => {
                            failed.get_or_insert((&c.rel, &case.name, by_file));
                        }
                        Outcome::Passed => passed = true,
                        Outcome::Skipped => skipped = true,
                    }
                }
            }
            let id = &spec.id;
            let (severity, message, remediation) = if let Some((rel, name, by_file)) = failed {
                let how = if by_file { "; matched by file" } else { "" };
                (
                    Severity::Error,
                    format!("spec `{id}`: a test in {rel} fails ({name}{how})"),
                    format!("fix the failing test or the code it exercises; `{id}` is not proven"),
                )
            } else if passed {
                continue;
            } else {
                let files = test_files.iter().copied().collect::<Vec<_>>().join(", ");
                let why = if skipped {
                    "every matching test was skipped"
                } else {
                    "no result names these files"
                };
                (
                    Severity::Warning,
                    format!(
                        "spec `{id}`: no test result covers its test citations in {files} ({why})"
                    ),
                    format!(
                        "run the tests that cite `{id}` and include their JUnit report in the results"
                    ),
                )
            };
            findings.push(Finding {
                check: CheckId::ProvenCoverage,
                severity,
                category: Category::Coverage,
                message,
                location: Some(Location {
                    path: file.path.clone(),
                    line: Some(spec.line),
                }),
                spec: Some(id.clone()),
                remediation: Some(remediation),
                related: Vec::new(),
            });
        }
    }
    findings
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::model::{ArrowIndex, SpecCitation, SpecFile, SpecId, SpecLine, Unmapped};

    fn repo(specs: &[(&str, SpecStatus)], cites: &[(&str, &str, CitationKind)]) -> LidRepo {
        let root = PathBuf::from("/proj");
        LidRepo {
            root_hld: None,
            skipped: Vec::new(),
            specs: vec![SpecFile {
                path: root.join("docs/intent/auth/auth-specs.md"),
                specs: specs
                    .iter()
                    .enumerate()
                    .map(|(i, (id, s))| SpecLine {
                        id: SpecId::parse(id).unwrap(),
                        status: *s,
                        text: "The system shall work.".into(),
                        line: i + 5,
                    })
                    .collect(),
                implementing_artifacts: vec![],
                lld: None,
                prefix: None,
                malformed: vec![],
            }],
            index: ArrowIndex {
                problems: Vec::new(),
                settings: crate::model::Settings::default(),
                schema_version: 2,
                last_updated: None,
                taxonomy: std::collections::BTreeMap::new(),
                arrows: std::collections::BTreeMap::new(),
                unmapped: Unmapped::default(),
            },
            root,
            llds: vec![],
            arrow_docs: vec![],
            citations: cites
                .iter()
                .map(|(id, file, kind)| SpecCitation {
                    id: SpecId::parse(id).unwrap(),
                    file: PathBuf::from(file),
                    line: 1,
                    kind: *kind,
                })
                .collect(),
            decision_docs: vec![],
        }
    }

    fn case(file: Option<&str>, classname: Option<&str>, outcome: Outcome) -> TestCase {
        TestCase {
            name: "t".into(),
            classname: classname.map(str::to_owned),
            file: file.map(str::to_owned),
            outcome,
        }
    }

    use SpecStatus::Implemented;

    #[test]
    fn the_test_name_is_read_from_the_block_header() {
        let name = test_name;
        assert_eq!(
            name(&["// @spec A-1", "#[test]", "fn logs_in() {"]).as_deref(),
            Some("logs_in")
        );
        assert_eq!(
            name(&["# @spec A-1", "@pytest.mark.slow", "def test_x(db):"]).as_deref(),
            Some("test_x")
        );
        assert_eq!(
            name(&["// @spec A-1", "it('logs in', () => {"]).as_deref(),
            Some("logs in")
        );
        assert_eq!(
            name(&["// @spec A-1", "test(`renders`, async () => {"]).as_deref(),
            Some("renders")
        );
        assert_eq!(
            name(&["// @spec A-1", "func TestLogin(t *testing.T) {"]).as_deref(),
            Some("TestLogin")
        );
        assert_eq!(
            name(&["// @spec A-1", "@Test", "void logsIn() {"]).as_deref(),
            Some("logsIn")
        );
        assert_eq!(
            name(&["// @spec A-1", "fun logsIn() {"]).as_deref(),
            Some("logsIn")
        );
        assert_eq!(name(&["// @spec A-1", "const x = 1;"]), None);
        assert_eq!(
            name(&["fn logs_in() {} // @spec A-1"]).as_deref(),
            Some("logs_in")
        );
        // A group names no single test, though a child below it does.
        assert_eq!(
            name(&[
                "// @spec A-1",
                "describe(\"auth\", () => {",
                "  it(\"logs in\", () => {});"
            ]),
            None
        );
        assert_eq!(
            name(&[
                "// @spec A-1",
                "#[cfg(test)]",
                "mod tests {",
                "    #[test]",
                "    fn a() {}"
            ]),
            None
        );
        assert_eq!(
            name(&["# @spec A-1", "class TestAuth:", "    def test_a(self):"]),
            None
        );
        assert_eq!(
            name(&["// @spec A-1", "const helper = 1;", "it(\"x\", () => {});"]),
            None
        );
    }

    #[test]
    fn a_case_names_a_test_by_suffix_or_with_parameters() {
        let case = |name: &str| TestCase {
            name: name.into(),
            classname: None,
            file: None,
            outcome: Outcome::Passed,
        };
        let names = |all: &[&str], test: &str| -> Vec<String> {
            let cases: Vec<TestCase> = all.iter().map(|n| case(n)).collect();
            let refs: Vec<&TestCase> = cases.iter().collect();
            cases_naming(&refs, test)
                .into_iter()
                .map(|c| c.name.clone())
                .collect()
        };
        for name in [
            "logs_in",
            "auth::tests::logs_in",
            "AuthTest.logs_in",
            "describe logs_in",
            "logs_in[2-a]",
            "logs_in()",
            "logs_in/subcase",
        ] {
            assert_eq!(names(&[name], "logs_in"), [name], "{name}");
        }
        for name in ["logs_in_twice", "not_logs_in", "xlogs_in", "logs"] {
            assert!(names(&[name], "logs_in").is_empty(), "{name}");
        }
        // A sibling whose title ends with this one's is not this test.
        assert_eq!(
            names(&["auth user logs in", "auth logs in"], "logs in"),
            ["auth logs in"]
        );
        // Namesakes in other groups may be the cited test: all count.
        assert_eq!(
            names(&["a::works", "bb::works"], "works"),
            ["a::works", "bb::works"]
        );
        assert_eq!(
            names(&["user saves", "admin saves"], "saves"),
            ["user saves", "admin saves"]
        );
        assert_eq!(
            names(&["t[1]", "t[2]", "suite t"], "t"),
            ["t[1]", "t[2]"],
            "parameterised runs all count"
        );
        // A title with brackets of its own matches the whole case name.
        assert_eq!(
            names(&["returns [] when empty"], "returns [] when empty").len(),
            1
        );
    }

    fn one(cases: &[TestCase]) -> Vec<(Severity, String)> {
        let r = repo(
            &[("AUTH-001", Implemented)],
            &[("AUTH-001", "tests/test_auth.py", CitationKind::Test)],
        );
        proven_coverage(&r, cases)
            .into_iter()
            .map(|f| {
                assert_eq!(f.check, CheckId::ProvenCoverage);
                assert_eq!(f.category, Category::Coverage);
                assert_eq!(f.location.as_ref().unwrap().line, Some(5));
                (f.severity, f.message)
            })
            .collect()
    }

    const NONE: Vec<(crate::checks::Severity, String)> = Vec::new();

    #[test]
    fn a_passing_case_proves_the_spec() {
        assert_eq!(
            one(&[case(Some("./tests/test_auth.py"), None, Outcome::Passed)]),
            NONE
        );
        assert_eq!(
            one(&[case(
                Some("/ci/work/tests/test_auth.py"),
                None,
                Outcome::Passed
            )]),
            NONE
        );
        assert_eq!(
            one(&[case(Some("test_auth.py"), None, Outcome::Passed)]),
            NONE
        );
    }

    #[test]
    fn a_failing_case_is_an_error() {
        let got = one(&[
            case(Some("tests/test_auth.py"), None, Outcome::Passed),
            case(Some("tests\\test_auth.py"), None, Outcome::Failed),
        ]);
        assert_eq!(
            got,
            [(
                Severity::Error,
                "spec `AUTH-001`: a test in tests/test_auth.py fails (t; matched by file)"
                    .to_owned()
            )]
        );
    }

    #[test]
    fn no_result_is_a_warning() {
        let got = one(&[case(Some("tests/test_other.py"), None, Outcome::Passed)]);
        assert_eq!(
            got,
            [(
                Severity::Warning,
                "spec `AUTH-001`: no test result covers its test citations in tests/test_auth.py (no result names these files)".to_owned()
            )]
        );
        // A suffix must stop at a `/`.
        assert_eq!(
            one(&[case(Some("st_auth.py"), None, Outcome::Passed)]).len(),
            1
        );
    }

    #[test]
    fn only_skipped_results_are_a_warning() {
        let got = one(&[case(Some("tests/test_auth.py"), None, Outcome::Skipped)]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, Severity::Warning);
        assert!(got[0].1.ends_with("(every matching test was skipped)"));
    }

    #[test]
    fn a_classname_matches_the_file_without_extension() {
        let r = repo(
            &[("AUTH-001", Implemented), ("AUTH-002", Implemented)],
            &[
                (
                    "AUTH-001",
                    "src/test/java/com/example/AuthTest.java",
                    CitationKind::Test,
                ),
                ("AUTH-002", "tests/auth_flow.rs", CitationKind::Test),
            ],
        );
        let cases = [
            case(None, Some("com.example.AuthTest"), Outcome::Passed),
            case(None, Some("tests::auth_flow"), Outcome::Failed),
            case(None, Some("example.Other"), Outcome::Failed),
        ];
        let f = proven_coverage(&r, &cases);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].spec.as_ref().unwrap().as_str(), "AUTH-002");
        assert_eq!(f[0].severity, Severity::Error);
    }

    #[test]
    fn a_nextest_binary_id_matches_the_crate_integration_test() {
        let r = repo(
            &[("AUTH-001", Implemented), ("AUTH-002", Implemented)],
            &[
                (
                    "AUTH-001",
                    "crates/lid-cli/tests/check.rs",
                    CitationKind::Test,
                ),
                (
                    "AUTH-002",
                    "crates/lid-cli/tests/stamp.rs",
                    CitationKind::Test,
                ),
            ],
        );
        let cases = [
            case(None, Some("lid-cli::check"), Outcome::Failed),
            case(None, Some("lid-cli::stamp"), Outcome::Passed),
            // Another crate's binary of the same name is not this file's.
            case(None, Some("lid-core::stamp"), Outcome::Failed),
        ];
        let f = proven_coverage(&r, &cases);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].spec.as_ref().unwrap().as_str(), "AUTH-001");
        assert_eq!(f[0].severity, Severity::Error);
    }

    #[test]
    fn specs_without_test_citations_or_not_implemented_are_skipped() {
        let r = repo(
            &[
                ("AUTH-001", Implemented),
                ("AUTH-002", SpecStatus::Open),
                ("AUTH-003", Implemented),
            ],
            &[
                ("AUTH-001", "src/auth.rs", CitationKind::Code),
                ("AUTH-002", "tests/auth.rs", CitationKind::Test),
            ],
        );
        assert_eq!(
            proven_coverage(&r, &[]),
            Vec::<crate::checks::Finding>::new()
        );
    }
    fn cited(path: &str, cases: &[TestCase]) -> Vec<(Severity, String)> {
        let r = repo(
            &[("AUTH-001", Implemented)],
            &[("AUTH-001", path, CitationKind::Test)],
        );
        proven_coverage(&r, cases)
            .into_iter()
            .map(|f| (f.severity, f.message))
            .collect()
    }

    #[test]
    fn a_classname_with_a_nested_class_or_test_class_matches_its_file() {
        let got = cited(
            "src/test/java/com/example/AuthTest.java",
            &[
                case(None, Some("com.example.AuthTest"), Outcome::Passed),
                case(None, Some("com.example.AuthTest$Inner"), Outcome::Failed),
            ],
        );
        assert_eq!(got.first().map(|g| g.0), Some(Severity::Error), "{got:?}");
        let got = cited(
            "tests/test_auth.py",
            &[case(
                None,
                Some("tests.test_auth.TestLogin"),
                Outcome::Failed,
            )],
        );
        assert_eq!(got.first().map(|g| g.0), Some(Severity::Error), "{got:?}");
        // A class of another file still does not match.
        let got = cited(
            "tests/test_auth.py",
            &[case(
                None,
                Some("tests.test_authx.TestLogin"),
                Outcome::Failed,
            )],
        );
        assert_eq!(got.first().map(|g| g.0), Some(Severity::Warning), "{got:?}");
    }

    #[test]
    fn an_empty_file_attribute_falls_back_to_the_classname() {
        let got = cited(
            "src/test/java/com/example/AuthTest.java",
            &[case(
                Some(""),
                Some("com.example.AuthTest"),
                Outcome::Failed,
            )],
        );
        assert_eq!(got.first().map(|g| g.0), Some(Severity::Error), "{got:?}");
    }

    #[test]
    fn several_citing_files_fail_if_any_fails_and_pass_if_one_passes() {
        let r = repo(
            &[("AUTH-001", Implemented)],
            &[
                ("AUTH-001", "tests/a.py", CitationKind::Test),
                ("AUTH-001", "tests/b.py", CitationKind::Test),
            ],
        );
        let f = proven_coverage(&r, &[case(Some("tests/a.py"), None, Outcome::Passed)]);
        assert!(f.is_empty(), "{f:?}");
        let f = proven_coverage(
            &r,
            &[
                case(Some("tests/a.py"), None, Outcome::Passed),
                case(Some("tests/b.py"), None, Outcome::Failed),
            ],
        );
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].severity, Severity::Error);
        assert!(f[0].message.contains("tests/b.py"), "{f:?}");
    }
}
