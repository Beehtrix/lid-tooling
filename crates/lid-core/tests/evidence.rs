//! The evidence a project's settings bring in: `settings.results` (JUnit
//! results, for `proven-coverage`), `settings.base` (a git revision, for
//! `lost-links`), and `staleness` against `lidc stamp`'s records.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

use lid_core::LidRepo;
use lid_core::checks::{Check, CheckId, Severity};
use lid_core::lost_links::{BaseCache, LostLinksError, lost_links_since};
use lid_core::settings::{
    EvidenceError, base_findings, base_findings_cached, results_findings, results_from,
};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// AUTH-001 and AUTH-002 cited above one test each; AUTH-003 and AUTH-004
/// stacked above one test.
fn project(root: &Path, settings: &str) -> LidRepo {
    write(
        root,
        "docs/arrows/index.yaml",
        &format!(
            "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n{settings}"
        ),
    );
    write(root, "docs/arrows/auth.md", "# auth\n");
    write(
        root,
        "docs/intent/auth/auth-specs.md",
        "# auth\n\n- [x] **AUTH-001**: a.\n- [x] **AUTH-002**: b.\n- [x] **AUTH-003**: c.\n- [x] **AUTH-004**: d.\n",
    );
    write(
        root,
        "tests/auth.rs",
        "// @spec AUTH-001\n#[test]\nfn one() {}\n\n// @spec AUTH-002\n#[test]\nfn two() {}\n\n// @spec AUTH-003\n// @spec AUTH-004\n#[test]\nfn both() {}\n\n#[test]\nfn other() {}\n",
    );
    write(
        root,
        "reports/junit.xml",
        "<testsuite name=\"t\">\n  <testcase name=\"one\" file=\"tests/auth.rs\"/>\n  <testcase name=\"two\" file=\"tests/auth.rs\"><failure/></testcase>\n  <testcase name=\"both\" file=\"tests/auth.rs\"/>\n  <testcase name=\"other\" file=\"tests/auth.rs\"><failure/></testcase>\n</testsuite>\n",
    );
    LidRepo::discover(root).unwrap()
}

fn specs(findings: &[lid_core::Finding]) -> Vec<(String, Severity)> {
    findings
        .iter()
        .map(|f| (f.spec.as_ref().unwrap().to_string(), f.severity))
        .collect()
}

#[test]
fn settings_results_are_read_from_the_root() {
    let dir = tempfile::tempdir().unwrap();
    let repo = project(dir.path(), "settings:\n  results: [reports/*.xml]\n");
    let got = results_findings(&repo).unwrap();
    // Stacked citations share `both`, which passes: only AUTH-002 fails.
    assert_eq!(specs(&got), [("AUTH-002".to_owned(), Severity::Error)]);
    assert!(
        got[0].message.ends_with("fails (two)"),
        "{}",
        got[0].message
    );
    assert_eq!(
        specs(&results_from(&repo, dir.path(), &["reports/junit.xml".to_owned()]).unwrap()),
        specs(&got)
    );

    let none = project(dir.path(), "");
    assert_eq!(
        results_findings(&none).unwrap(),
        [] as [lid_core::Finding; 0]
    );
    let missing = project(dir.path(), "settings:\n  results: [nothing/*.xml]\n");
    assert!(matches!(
        results_findings(&missing),
        Err(EvidenceError::Results(_))
    ));
}

#[cfg(unix)]
#[test]
fn settings_results_do_not_follow_a_symlink_out() {
    let outside = tempfile::tempdir().unwrap();
    write(
        outside.path(),
        "x.xml",
        "<testsuite><testcase name=\"one\" file=\"tests/auth.rs\"/></testsuite>\n",
    );
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("out")).unwrap();
    let repo = project(dir.path(), "settings:\n  results: [out/*.xml]\n");
    assert!(matches!(
        results_findings(&repo),
        Err(EvidenceError::Outside { .. })
    ));
}

fn git(dir: &Path, args: &[&str]) -> bool {
    std::process::Command::new("git")
        // Ignore a repository named by the environment (git sets GIT_DIR in hooks and `rebase --exec`).
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_COMMON_DIR")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=lid",
            "-c",
            "user.email=lid@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .env(
            "GIT_CONFIG_GLOBAL",
            std::env::temp_dir().join("lid-tooling-tests-no-gitconfig"),
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(args)
        .output()
        .is_ok_and(|o| o.status.success())
}

#[test]
fn settings_base_reports_lost_links() {
    let dir = tempfile::tempdir().unwrap();
    if !git(dir.path(), &["--version"]) {
        eprintln!("git is not on PATH; skipping");
        return;
    }
    let root = dir.path();
    project(root, "");
    assert!(git(root, &["init", "-q"]));
    assert!(git(root, &["add", "-A"]));
    assert!(git(root, &["commit", "-q", "-m", "base"]));
    write(
        root,
        "docs/intent/auth/auth-specs.md",
        "# auth\n\n- [ ] **AUTH-001**: a.\n- [x] **AUTH-002**: b.\n- [x] **AUTH-003**: c.\n- [x] **AUTH-004**: d.\n",
    );
    write(
        root,
        "tests/auth.rs",
        "// @spec AUTH-002\n#[test]\nfn two() {}\n// @spec AUTH-003, AUTH-004\nfn both() {}\n",
    );
    let repo = project_index(root, "settings:\n  base: HEAD\n");
    let lost = base_findings(&repo).unwrap();
    assert_eq!(specs(&lost), [("AUTH-001".to_owned(), Severity::Warning)]);
    assert_eq!(lost[0].check, CheckId::LostLinks);
    assert_eq!(
        specs(&lost_links_since(&repo, "HEAD").unwrap()),
        specs(&lost)
    );
    assert_eq!(
        base_findings(&project_index(root, "")).unwrap(),
        [] as [lid_core::Finding; 0]
    );

    // A revision whose tree has no LID project at this path.
    assert!(git(root, &["checkout", "-q", "--orphan", "empty"]));
    assert!(git(root, &["rm", "-rqf", "--cached", "."]));
    write(root, "README.md", "not a LID project\n");
    assert!(git(root, &["add", "README.md"]));
    assert!(git(root, &["commit", "-q", "-m", "empty"]));
    let got = lost_links_since(&repo, "empty");
    assert!(
        matches!(got, Err(LostLinksError::NoProject { .. })),
        "{got:?}"
    );
}

#[test]
fn a_cached_base_is_extracted_again_only_when_its_commit_moves() {
    let dir = tempfile::tempdir().unwrap();
    if !git(dir.path(), &["--version"]) {
        eprintln!("git is not on PATH; skipping");
        return;
    }
    let root = dir.path();
    project(root, "");
    assert!(git(root, &["init", "-q"]));
    assert!(git(root, &["add", "-A"]));
    assert!(git(root, &["commit", "-q", "-m", "base"]));
    // AUTH-001 loses its marker and its last citation.
    write(
        root,
        "docs/intent/auth/auth-specs.md",
        "# auth\n\n- [ ] **AUTH-001**: a.\n- [x] **AUTH-002**: b.\n- [x] **AUTH-003**: c.\n- [x] **AUTH-004**: d.\n",
    );
    write(
        root,
        "tests/auth.rs",
        "// @spec AUTH-002\n#[test]\nfn two() {}\n// @spec AUTH-003, AUTH-004\nfn both() {}\n",
    );
    let repo = project_index(root, "settings:\n  base: HEAD\n");
    let mut cache = BaseCache::default();
    let first = base_findings_cached(&repo, &mut cache).unwrap();
    assert_eq!(specs(&first), [("AUTH-001".to_owned(), Severity::Warning)]);
    assert_eq!(specs(&first), specs(&base_findings(&repo).unwrap()));
    // Unmoved: the same findings, from the same extraction.
    assert_eq!(
        specs(&base_findings_cached(&repo, &mut cache).unwrap()),
        specs(&first)
    );
    assert_eq!(cache.extractions(), 1);

    // HEAD moves to a commit where AUTH-001 is already uncited.
    assert!(git(root, &["add", "-A"]));
    assert!(git(root, &["commit", "-q", "-m", "drop"]));
    let moved = base_findings_cached(&repo, &mut cache).unwrap();
    assert_eq!(specs(&moved), Vec::<(String, Severity)>::new());
    assert_eq!(cache.extractions(), 2);
}

/// Rewrite only the index, keeping the files the test changed.
fn project_index(root: &Path, settings: &str) -> LidRepo {
    write(
        root,
        "docs/arrows/index.yaml",
        &format!(
            "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n{settings}"
        ),
    );
    LidRepo::discover(root).unwrap()
}

#[test]
fn the_staleness_check_reports_a_changed_stamped_spec() {
    let dir = tempfile::tempdir().unwrap();
    let repo = project(dir.path(), "");
    lid_core::stamp::stamp(&repo, None, "ok").unwrap();
    let check = lid_core::checks::staleness::StalenessCheck;
    assert_eq!(check.run(&repo), [] as [lid_core::Finding; 0]);
    write(
        dir.path(),
        "docs/intent/auth/auth-specs.md",
        "# auth\n\n- [x] **AUTH-001**: a, changed.\n- [x] **AUTH-002**: b.\n- [x] **AUTH-003**: c.\n- [x] **AUTH-004**: d.\n",
    );
    let repo = LidRepo::discover(dir.path()).unwrap();
    assert_eq!(
        specs(&check.run(&repo)),
        [("AUTH-001".to_owned(), Severity::Warning)]
    );
}
