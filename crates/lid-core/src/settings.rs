//! Project settings: the `settings:` block of `index.yaml`, which every
//! front end reads so the editor, CI and agents agree on what is checked.
//!
//! ```yaml
//! settings:
//!   checks: [reverse-orphan, coverage]   # run when none are asked for
//!   fail_on: warning                     # lidc check's default --fail-on
//!   baseline: lid-baseline.json          # findings it records are set aside
//!   results: [target/test-results/**/*.xml]  # JUnit results, for proven-coverage
//!   base: main                           # git revision, for lost-links
//! ```
//!
//! An entry that cannot be used is ignored and reported as a `schema`
//! finding, like the loader's other repairs, so one typo does not stop the
//! project from being checked.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use crate::LidRepo;
use crate::baseline::{Baseline, Split};
use crate::checks::{CheckId, Finding, Severity, all_checks};
use crate::model::{IndexProblem, Settings};

/// The usable part of a project's settings.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectSettings {
    /// The checks to run by default; `None` means every check that is not
    /// opt-in.
    pub checks: Option<BTreeSet<CheckId>>,
    /// Checks added to that default set.
    pub enable: BTreeSet<CheckId>,
    pub fail_on: Option<Severity>,
    /// The baseline file, relative to the project root.
    pub baseline: Option<PathBuf>,
    /// JUnit XML paths or globs, relative to the project root.
    pub results: Vec<String>,
    /// The git revision to compare with.
    pub base: Option<String>,
}

/// Whether `v` is a non-empty path inside the root: not absolute, no `..`.
fn inside_root(v: &str) -> bool {
    !v.is_empty()
        && !v.starts_with(['/', '\\'])
        && Path::new(v)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

impl ProjectSettings {
    /// Whether [`run_checks`] runs check `id` when no checks are requested.
    #[must_use]
    pub fn runs(&self, id: CheckId) -> bool {
        self.enable.contains(&id)
            || self
                .checks
                .as_ref()
                .map_or(!id.is_opt_in(), |c| c.contains(&id))
    }
}

/// Validate `raw`: the usable settings, and a problem for each entry left out.
#[must_use]
pub fn resolve(raw: &Settings) -> (ProjectSettings, Vec<IndexProblem>) {
    let mut problems = Vec::new();
    let mut checks = BTreeSet::new();
    for id in &raw.checks {
        match id.parse::<CheckId>() {
            Ok(c) => {
                checks.insert(c);
            }
            Err(e) => problems.push(IndexProblem {
                key: "settings.checks".into(),
                message: format!("settings.checks: {e}; it was ignored"),
                line: None,
            }),
        }
    }
    let mut enable = BTreeSet::new();
    for id in &raw.enable {
        match id.parse::<CheckId>() {
            Ok(c) => {
                enable.insert(c);
            }
            Err(e) => problems.push(IndexProblem {
                key: "settings.enable".into(),
                message: format!("settings.enable: {e}; it was ignored"),
                line: None,
            }),
        }
    }
    let fail_on = raw.fail_on.as_deref().and_then(|v| {
        v.parse::<Severity>()
            .map_err(|e| {
                problems.push(IndexProblem {
                    key: "settings.fail_on".into(),
                    message: format!("settings.fail_on: {e}; it was ignored"),
                    line: None,
                });
            })
            .ok()
    });
    let baseline = raw.baseline.as_deref().and_then(|v| {
        if inside_root(v) {
            Some(PathBuf::from(v))
        } else {
            problems.push(IndexProblem {
                key: "settings.baseline".into(),
                message: format!(
                    "settings.baseline `{v}` must be a path relative to the project root, without `..`; it was ignored"
                ),
                line: None,
            });
            None
        }
    });
    let mut results = Vec::new();
    for v in &raw.results {
        if inside_root(v) {
            results.push(v.clone());
        } else {
            problems.push(IndexProblem {
                key: "settings.results".into(),
                message: format!(
                    "settings.results `{v}` must be a path or glob relative to the project root, without `..`; it was ignored"
                ),
                line: None,
            });
        }
    }
    let base = raw.base.as_deref().and_then(|v| {
        if v.trim().is_empty() || v.starts_with('-') {
            problems.push(IndexProblem {
                key: "settings.base".into(),
                message: format!(
                    "settings.base `{v}` must be a git revision such as `main`, not empty or starting with `-`; it was ignored"
                ),
                line: None,
            });
            None
        } else {
            Some(v.to_owned())
        }
    });
    let settings = ProjectSettings {
        checks: (!raw.checks.is_empty() && !checks.is_empty()).then_some(checks),
        enable,
        fail_on,
        baseline,
        results,
        base,
    };
    (settings, problems)
}

impl LidRepo {
    /// The project's usable settings; see [`crate::settings`].
    #[must_use]
    pub fn settings(&self) -> ProjectSettings {
        resolve(&self.index.settings).0
    }
}

/// Whether `id` runs when no checks are asked for: it is in
/// `settings.enable` or `settings.checks`, or, without `settings.checks`,
/// it is not [opt-in](CheckId::is_opt_in).
#[must_use]
pub fn runs_by_default(repo: &LidRepo, id: CheckId) -> bool {
    repo.settings().runs(id)
}

/// Run `requested` checks, or the project's `settings.checks` when it is
/// `None`, or else every check that is not [opt-in](CheckId::is_opt_in).
/// When the settings leave `schema` out, their own problems are still
/// reported as `schema` findings.
#[must_use]
pub fn run_checks(repo: &LidRepo, requested: Option<&BTreeSet<CheckId>>) -> Vec<Finding> {
    let settings = repo.settings();
    let mut findings: Vec<Finding> = all_checks()
        .iter()
        .filter(|c| runs(&settings, requested, c.id()))
        .flat_map(|c| c.run(repo))
        .collect();
    if requested.is_none() && !runs(&settings, None, CheckId::Schema) {
        // The settings chose the checks, so a broken entry in them must not
        // be hidden by the very list that leaves `schema` out.
        findings.extend(crate::checks::schema::problem_findings(repo, |key| {
            key == "settings" || key.starts_with("settings.")
        }));
    }
    findings
}

fn runs(settings: &ProjectSettings, requested: Option<&BTreeSet<CheckId>>, id: CheckId) -> bool {
    match requested {
        Some(r) => r.contains(&id),
        None => settings.runs(id),
    }
}

/// The checks whose findings a pass looked for: those [`run_checks`] runs
/// for `requested`, plus lost-links when `with_base` and proven-coverage
/// when `with_results`. Those two find something only from that input, so
/// they count only when it was given.
#[must_use]
pub fn checks_that_ran(
    repo: &LidRepo,
    requested: Option<&BTreeSet<CheckId>>,
    with_base: bool,
    with_results: bool,
) -> BTreeSet<CheckId> {
    let settings = repo.settings();
    let mut ran: BTreeSet<CheckId> = all_checks()
        .iter()
        .map(|c| c.id())
        .filter(|&id| !matches!(id, CheckId::LostLinks | CheckId::ProvenCoverage))
        .filter(|&id| runs(&settings, requested, id))
        .collect();
    if with_base {
        ran.insert(CheckId::LostLinks);
    }
    if with_results {
        ran.insert(CheckId::ProvenCoverage);
    }
    ran
}

/// Why `settings.results` or `settings.base` could not be applied.
#[derive(Debug, thiserror::Error)]
pub enum EvidenceError {
    #[error("settings.base {rev}: {source}")]
    Base {
        rev: String,
        source: crate::lost_links::LostLinksError,
    },
    #[error("settings.results: {0}")]
    Results(#[from] crate::junit::JunitError),
    #[error("settings.results: {} leads outside the project", path.display())]
    Outside { path: PathBuf },
}

/// The `lost-links` findings against `settings.base`, when it is set.
///
/// # Errors
/// When the revision cannot be compared with.
pub fn base_findings(repo: &LidRepo) -> Result<Vec<Finding>, EvidenceError> {
    match repo.settings().base {
        Some(rev) => crate::lost_links::lost_links_since(repo, &rev)
            .map_err(|source| EvidenceError::Base { rev, source }),
        None => Ok(Vec::new()),
    }
}

/// [`base_findings`] for a caller that checks the same project again and
/// again (`lid-lsp`): the base project is extracted only when the commit
/// `settings.base` names has moved since the last call with `cache`.
///
/// # Errors
/// When the revision cannot be compared with.
pub fn base_findings_cached(
    repo: &LidRepo,
    cache: &mut crate::lost_links::BaseCache,
) -> Result<Vec<Finding>, EvidenceError> {
    match repo.settings().base {
        Some(rev) => crate::lost_links::lost_links_since_cached(repo, &rev, cache)
            .map_err(|source| EvidenceError::Base { rev, source }),
        None => Ok(Vec::new()),
    }
}

/// The `proven-coverage` findings from the JUnit files `settings.results`
/// matches, read from the project root; none when it is not set. The
/// project names these files, so like `lid_check` it reads none outside it.
///
/// # Errors
/// When a pattern matches no file, a file holds no JUnit test case, or a
/// match leads outside the project through a symlink.
pub fn results_findings(repo: &LidRepo) -> Result<Vec<Finding>, EvidenceError> {
    let patterns = repo.settings().results;
    if patterns.is_empty() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for pattern in &patterns {
        files.extend(crate::junit::expand(&repo.root, pattern)?);
    }
    for file in &files {
        let inside = std::fs::canonicalize(file).is_ok_and(|real| real.starts_with(&repo.root));
        if !inside {
            return Err(EvidenceError::Outside {
                path: crate::baseline::root_relative(file, &repo.root).into(),
            });
        }
    }
    Ok(proven_from(repo, files)?)
}

/// The `proven-coverage` findings from the JUnit files `patterns` match,
/// relative to `dir`.
///
/// # Errors
/// When a pattern matches no file or a file holds no JUnit test case.
pub fn results_from(
    repo: &LidRepo,
    dir: &Path,
    patterns: &[String],
) -> Result<Vec<Finding>, crate::junit::JunitError> {
    let mut files = Vec::new();
    for pattern in patterns {
        files.extend(crate::junit::expand(dir, pattern)?);
    }
    proven_from(repo, files)
}

fn proven_from(
    repo: &LidRepo,
    mut files: Vec<PathBuf>,
) -> Result<Vec<Finding>, crate::junit::JunitError> {
    files.sort();
    files.dedup();
    let cases = crate::junit::read_results(&files)?;
    Ok(crate::proven::proven_coverage(repo, &cases))
}

/// Why a baseline could not be applied.
#[derive(Debug, thiserror::Error)]
pub enum ApplyBaselineError {
    #[error("reading baseline {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("reading baseline {path}: {source}")]
    Parse {
        path: PathBuf,
        source: crate::baseline::BaselineError,
    },
}

/// Split `findings`, the output of [`run_checks`] for `None`, by the
/// baseline at `path` (relative paths are taken from the project root).
///
/// # Errors
/// When the file cannot be read or is not a baseline.
pub fn split_by_baseline(
    repo: &LidRepo,
    findings: Vec<Finding>,
    path: &Path,
) -> Result<Split, ApplyBaselineError> {
    let file = repo.root.join(path);
    let text = std::fs::read_to_string(&file).map_err(|source| ApplyBaselineError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let baseline = Baseline::parse(&text).map_err(|source| ApplyBaselineError::Parse {
        path: path.to_path_buf(),
        source,
    })?;
    let ran = checks_that_ran(repo, None, false, false);
    Ok(baseline.split(findings, &repo.root, &ran))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn raw(checks: &[&str], fail_on: Option<&str>, baseline: Option<&str>) -> Settings {
        Settings {
            checks: checks.iter().map(|s| (*s).to_owned()).collect(),
            fail_on: fail_on.map(str::to_owned),
            baseline: baseline.map(str::to_owned),
            ..Settings::default()
        }
    }

    #[test]
    fn valid_settings_resolve_without_problems() {
        let (s, problems) = resolve(&raw(
            &["coverage", "reverse-orphan"],
            Some("warning"),
            Some("lid-baseline.json"),
        ));
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(
            s.checks.unwrap().into_iter().collect::<Vec<_>>(),
            [CheckId::Coverage, CheckId::ReverseOrphan]
        );
        assert_eq!(s.fail_on, Some(Severity::Warning));
        assert_eq!(s.baseline, Some(PathBuf::from("lid-baseline.json")));
    }

    #[test]
    fn unusable_entries_are_ignored_and_reported() {
        let (s, problems) = resolve(&raw(
            &["coverage", "reverse_orphan"],
            Some("fatal"),
            Some("../outside.json"),
        ));
        let keys: Vec<&str> = problems.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(
            keys,
            ["settings.checks", "settings.fail_on", "settings.baseline"]
        );
        assert_eq!(s.checks.unwrap().len(), 1);
        assert_eq!((s.fail_on, s.baseline), (None, None));
    }

    #[test]
    fn results_and_base_outside_the_rules_are_ignored_and_reported() {
        let raw = |results: &[&str], base: Option<&str>| Settings {
            results: results.iter().map(|s| (*s).to_owned()).collect(),
            base: base.map(str::to_owned),
            ..Settings::default()
        };
        let (s, problems) = resolve(&raw(&["reports/**/*.xml", "./r.xml"], Some("main")));
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(s.results, ["reports/**/*.xml", "./r.xml"]);
        assert_eq!(s.base.as_deref(), Some("main"));
        // A block that sets only `base` still counts as settings.
        let base_only_is_empty = raw(&[], Some("main")).is_empty();
        assert!(!base_only_is_empty);

        for (results, base) in [
            (&["/abs/*.xml"][..], Some("-x")),
            (&["../up.xml"][..], Some("")),
            (&["\\\\host\\r.xml"][..], Some("--output=x")),
            (&["/abs/r.xml"][..], Some("  ")),
        ] {
            let (s, problems) = resolve(&raw(results, base));
            let keys: Vec<&str> = problems.iter().map(|p| p.key.as_str()).collect();
            assert_eq!(
                keys,
                ["settings.results", "settings.base"],
                "{results:?} {base:?}"
            );
            assert!(s.results.is_empty() && s.base.is_none());
        }
    }

    #[test]
    fn a_list_of_only_unknown_checks_means_all_checks() {
        let (s, problems) = resolve(&raw(&["nope"], None, None));
        assert_eq!(s.checks, None);
        assert_eq!(problems.len(), 1);
    }

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// A project whose one spec breaks both opt-in checks and no other.
    fn opt_in_project(root: &Path, settings: &str) -> LidRepo {
        write(
            root,
            "docs/arrows/index.yaml",
            &format!(
                "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n{settings}"
            ),
        );
        write(
            root,
            "docs/arrows/auth.md",
            "# auth\n\n## References\n\n### EARS\n\n- docs/intent/auth/auth-specs.md\n",
        );
        write(
            root,
            "docs/intent/auth/auth-specs.md",
            "# auth\n\n- [x] **AUTH-001**: Users log in fast.\n",
        );
        write(root, "tests/auth.rs", "// @spec AUTH-001\n");
        LidRepo::discover(root).unwrap()
    }

    fn checks_of(findings: &[Finding]) -> BTreeSet<CheckId> {
        findings.iter().map(|f| f.check).collect()
    }

    #[test]
    fn opt_in_checks_do_not_run_by_default() {
        let dir = tempfile::tempdir().unwrap();
        let repo = opt_in_project(dir.path(), "");
        let got = checks_of(&run_checks(&repo, None));
        assert!(!got.contains(&CheckId::EarsLint), "{got:?}");
        assert!(!got.contains(&CheckId::CodeCoverage), "{got:?}");
        assert!(CheckId::EarsLint.is_opt_in() && CheckId::CodeCoverage.is_opt_in());
        assert_eq!(
            CheckId::ALL.iter().filter(|c| c.is_opt_in()).count(),
            4,
            "only ears-lint, code-coverage, lost-links and proven-coverage are opt-in"
        );
    }

    #[test]
    fn opt_in_checks_run_when_listed_in_settings() {
        let dir = tempfile::tempdir().unwrap();
        let repo = opt_in_project(
            dir.path(),
            "settings:\n  checks: [ears-lint, code-coverage]\n  ears_lint:\n    imprecise_terms: [fast]\n",
        );
        let findings = run_checks(&repo, None);
        assert_eq!(
            checks_of(&findings),
            [CheckId::EarsLint, CheckId::CodeCoverage].into()
        );
        let messages: Vec<&str> = findings.iter().map(|f| f.message.as_str()).collect();
        assert!(
            messages.contains(
                &"spec `AUTH-001` uses the imprecise term `fast`; say what it means measurably"
            ),
            "{messages:?}"
        );
    }

    #[test]
    fn opt_in_checks_run_when_requested() {
        let dir = tempfile::tempdir().unwrap();
        let repo = opt_in_project(dir.path(), "settings:\n  checks: [coverage]\n");
        let requested: BTreeSet<CheckId> = [CheckId::CodeCoverage].into();
        assert_eq!(checks_of(&run_checks(&repo, Some(&requested))), requested);
    }

    fn problem_keys(repo: &LidRepo) -> Vec<&str> {
        repo.index.problems.iter().map(|p| p.key.as_str()).collect()
    }

    #[test]
    fn an_unknown_settings_key_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let repo = opt_in_project(
            dir.path(),
            "settings:\n  fail-on: warning\n  ears_lint:\n    terms: [fast]\n",
        );
        assert_eq!(
            problem_keys(&repo),
            ["settings.fail-on", "settings.ears_lint.terms"]
        );
        assert!(
            repo.index.problems[0].message.contains("`fail_on`"),
            "{:?}",
            repo.index.problems
        );
    }

    #[test]
    fn results_and_base_are_known_settings() {
        let dir = tempfile::tempdir().unwrap();
        let repo = opt_in_project(
            dir.path(),
            "settings:\n  results: [reports/*.xml]\n  base: main\n",
        );
        assert!(problem_keys(&repo).is_empty(), "{:?}", repo.index.problems);
        let settings = repo.settings();
        assert_eq!(settings.results, ["reports/*.xml"]);
        assert_eq!(settings.base.as_deref(), Some("main"));
    }

    #[test]
    fn a_wrong_shaped_settings_value_is_reported_not_fatal() {
        for (settings, key) in [
            ("settings:\n  checks: coverage\n", "settings.checks"),
            ("settings:\n  enable: [ears-lint, 3]\n", "settings.enable"),
            ("settings:\n  fail_on: [warning]\n", "settings.fail_on"),
            ("settings:\n  baseline: {a: 1}\n", "settings.baseline"),
            ("settings:\n  results: reports/*.xml\n", "settings.results"),
            ("settings:\n  base: [main]\n", "settings.base"),
            ("settings: [coverage]\n", "settings"),
            ("settings:\n  ears_lint: 3\n", "settings.ears_lint"),
            (
                "settings:\n  ears_lint:\n    imprecise_terms: fast\n",
                "settings.ears_lint.imprecise_terms",
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let repo = opt_in_project(dir.path(), settings);
            assert_eq!(problem_keys(&repo), [key], "{settings}");
            assert_eq!(repo.settings(), ProjectSettings::default(), "{settings}");
        }
    }

    #[test]
    fn settings_problems_are_reported_when_settings_leave_schema_out() {
        let dir = tempfile::tempdir().unwrap();
        let repo = opt_in_project(
            dir.path(),
            "settings:\n  checks: [coverage, bogus]\n  fail-on: warning\n",
        );
        let schema: Vec<String> = run_checks(&repo, None)
            .into_iter()
            .filter(|f| f.check == CheckId::Schema)
            .map(|f| f.message)
            .collect();
        assert_eq!(schema.len(), 2, "{schema:?}");
        assert!(schema.iter().any(|m| m.contains("bogus")), "{schema:?}");
        assert!(schema.iter().any(|m| m.contains("fail-on")), "{schema:?}");
        let only: BTreeSet<CheckId> = [CheckId::Coverage].into();
        assert!(
            run_checks(&repo, Some(&only))
                .iter()
                .all(|f| f.check != CheckId::Schema),
            "an explicit selection is the user's choice"
        );
    }

    #[test]
    fn enable_only_settings_survive_an_index_round_trip() {
        let raw: Settings = serde_yaml_ng::from_str("enable: [ears-lint]\n").unwrap();
        assert!(!raw.is_empty(), "enable-only settings reported empty");
        let idx: crate::model::ArrowIndex =
            serde_yaml_ng::from_str("schema_version: 2\nsettings:\n  enable: [ears-lint]\n")
                .unwrap();
        assert_eq!(idx.settings, raw);
        let yaml = serde_yaml_ng::to_string(&idx).unwrap();
        let back: crate::model::ArrowIndex = serde_yaml_ng::from_str(&yaml).unwrap();
        assert_eq!(back.settings, idx.settings, "{yaml}");
    }

    #[test]
    fn enable_adds_to_a_restrictive_checks_list_and_reports_unknown_ids() {
        let dir = tempfile::tempdir().unwrap();
        let repo = opt_in_project(
            dir.path(),
            "settings:\n  checks: [coverage]\n  enable: [ears-lint, bogus]\n",
        );
        let got = checks_of(&run_checks(&repo, None));
        assert!(got.contains(&CheckId::EarsLint), "{got:?}");
        let keys: Vec<String> = resolve(&repo.index.settings)
            .1
            .into_iter()
            .map(|p| p.key)
            .collect();
        assert_eq!(keys, ["settings.enable"]);
    }

    #[test]
    fn ears_lint_settings_parse_and_round_trip() {
        let raw: Settings = serde_yaml_ng::from_str(
            "checks: [ears-lint]\nears_lint:\n  imprecise_terms: [fast, user-friendly]\n",
        )
        .unwrap();
        assert_eq!(raw.ears_lint.imprecise_terms, ["fast", "user-friendly"]);
        assert!(!raw.is_empty());
        let only_terms: Settings =
            serde_yaml_ng::from_str("ears_lint:\n  imprecise_terms: [fast]\n").unwrap();
        assert!(!only_terms.is_empty());
        assert!(Settings::default().is_empty());
        let back: Settings =
            serde_yaml_ng::from_str(&serde_yaml_ng::to_string(&raw).unwrap()).unwrap();
        assert_eq!(back, raw);
        assert!(
            !serde_yaml_ng::to_string(&Settings::default())
                .unwrap()
                .contains("ears_lint")
        );
    }
}
