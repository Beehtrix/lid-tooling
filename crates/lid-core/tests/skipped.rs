//! Discovery reports each link or reference it refuses for leading outside
//! the project, as a `schema` warning that names only what the project holds.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use lid_core::settings::run_checks;
use lid_core::{CheckId, Finding, LidRepo, Severity, Skipped};

const SECRET: &str = "TOP-SECRET-X-001";

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// A temp dir holding `proj/` and, beside it, `shared/x-specs.md` (when
/// `outside_exists`) whose content must never reach a finding.
fn parent(outside_exists: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("proj")).unwrap();
    if outside_exists {
        write(
            dir.path(),
            "shared/x-specs.md",
            &format!("# x\n\n- [x] **X-001**: {SECRET}\n"),
        );
    }
    dir
}

fn schema_1(root: &Path, ears: &[&str]) {
    write(
        root,
        "docs/arrows/index.yaml",
        "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
    );
    let bullets = ears
        .iter()
        .fold(String::new(), |acc, e| acc + "- " + e + "\n");
    write(
        root,
        "docs/arrows/auth.md",
        &format!("# auth\n\n## References\n\n### EARS\n{bullets}"),
    );
    write(
        root,
        "docs/specs/auth-specs.md",
        "# auth\n\n- [x] **AUTH-001**: The system shall log in.\n",
    );
}

fn schema_2(root: &Path, arrow_refs: &str) {
    write(
        root,
        "docs/arrows/index.yaml",
        "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
    );
    write(
        root,
        "docs/arrows/auth.md",
        &format!("# auth\n\n## References\n\n{arrow_refs}"),
    );
    write(
        root,
        "docs/intent/login/login-specs.md",
        "# login\n\n- [x] **LOGIN-001**: The system shall log in.\n",
    );
}

fn findings(root: &Path) -> (LidRepo, Vec<Finding>) {
    let repo = LidRepo::discover(root).unwrap();
    let findings = run_checks(&repo, None);
    (repo, findings)
}

fn of(findings: &[Finding], check: CheckId) -> Vec<&Finding> {
    findings.iter().filter(|f| f.check == check).collect()
}

/// The text a finding shows: its message and remediation.
fn text(f: &Finding) -> String {
    format!("{}\n{}", f.message, f.remediation.as_deref().unwrap_or(""))
}

/// The one skip warning, after checking that nothing about `outside` leaks.
fn only_skip_warning<'a>(findings: &'a [Finding], outside: &Path) -> &'a Finding {
    let schema = of(findings, CheckId::Schema);
    assert_eq!(schema.len(), 1, "{findings:#?}");
    let w = schema[0];
    assert_eq!(w.severity, Severity::Warning);
    let shown = text(w);
    let real = fs::canonicalize(outside).unwrap_or_else(|_| outside.to_path_buf());
    for leak in [outside.display().to_string(), real.display().to_string()] {
        assert!(!shown.contains(&leak), "names the outside path: {shown}");
    }
    assert!(
        !shown.contains(SECRET),
        "shows the outside content: {shown}"
    );
    assert!(
        !shown.contains("X-001"),
        "shows the outside content: {shown}"
    );
    w
}

const REF_MESSAGE: &str = "arrow `docs/arrows/auth.md` lists `../shared/x-specs.md`, which leads \
outside the project or to a hidden path; it was not loaded";
const REMEDIATION: &str = "copy the file into the project, or remove the link or reference";

#[test]
fn a_schema_1_dotdot_reference_to_an_existing_file_is_one_warning() {
    let dir = parent(true);
    let root = dir.path().join("proj");
    schema_1(&root, &["docs/specs/auth-specs.md", "../shared/x-specs.md"]);
    let (repo, findings) = findings(&root);

    let w = only_skip_warning(&findings, &dir.path().join("shared"));
    assert_eq!(w.message, REF_MESSAGE);
    assert_eq!(w.remediation.as_deref(), Some(REMEDIATION));
    assert_eq!(
        w.location.as_ref().unwrap().path,
        repo.root.join("docs/arrows/auth.md")
    );
    assert!(
        of(&findings, CheckId::ReferenceCoherence).is_empty(),
        "{findings:#?}"
    );
    assert_eq!(
        repo.skipped,
        vec![Skipped::Reference {
            arrow_doc: repo.root.join("docs/arrows/auth.md"),
            raw: "../shared/x-specs.md".to_owned(),
        }]
    );
    assert_eq!(repo.specs.len(), 1);
}

#[test]
fn a_schema_1_dotdot_reference_to_a_missing_file_reads_the_same() {
    let dir = parent(false);
    let root = dir.path().join("proj");
    schema_1(&root, &["docs/specs/auth-specs.md", "../shared/x-specs.md"]);
    let (_repo, findings) = findings(&root);

    let w = only_skip_warning(&findings, &dir.path().join("shared"));
    assert_eq!(w.message, REF_MESSAGE);
    assert_eq!(w.remediation.as_deref(), Some(REMEDIATION));
    assert!(
        of(&findings, CheckId::ReferenceCoherence).is_empty(),
        "{findings:#?}"
    );
}

#[test]
fn a_schema_2_absolute_reference_outside_is_one_warning_and_not_probed() {
    let dir = parent(true);
    let root = dir.path().join("proj");
    let outside = dir.path().join("shared/x-specs.md");
    schema_2(&root, &format!("### LLD\n- {}\n", outside.display()));
    let (_repo, findings) = findings(&root);

    let schema = of(&findings, CheckId::Schema);
    assert_eq!(schema.len(), 1, "{findings:#?}");
    assert_eq!(schema[0].severity, Severity::Warning);
    assert!(!text(schema[0]).contains(SECRET));
    assert!(
        of(&findings, CheckId::ReferenceCoherence).is_empty(),
        "{findings:#?}"
    );
}

#[test]
fn a_schema_2_symlinked_node_folder_is_one_warning() {
    let dir = parent(false);
    let root = dir.path().join("proj");
    schema_2(&root, "");
    write(
        dir.path(),
        "outside/auth-specs.md",
        &format!("# auth\n\n- [x] **X-001**: {SECRET}\n"),
    );
    write(
        dir.path(),
        "outside/decisions/d.md",
        &format!("# {SECRET}\n"),
    );
    symlink("../../../outside", root.join("docs/intent/auth")).unwrap();
    let (repo, findings) = findings(&root);

    let w = only_skip_warning(&findings, &dir.path().join("outside"));
    assert_eq!(
        w.message,
        "`docs/intent/auth` leads outside the project or to a hidden path and was not loaded"
    );
    assert_eq!(w.remediation.as_deref(), Some(REMEDIATION));
    assert_eq!(
        w.location.as_ref().unwrap().path,
        repo.root.join("docs/intent/auth")
    );
    assert_eq!(
        repo.skipped,
        vec![Skipped::Link {
            path: repo.root.join("docs/intent/auth"),
        }]
    );
}

#[test]
fn a_visible_link_to_an_in_project_hidden_file_is_one_warning() {
    let dir = parent(false);
    let root = dir.path().join("proj");
    schema_2(&root, "");
    write(&root, ".secret", &format!("- [x] **X-001**: {SECRET}\n"));
    symlink(
        "../../../.secret",
        root.join("docs/intent/login/notes-specs.md"),
    )
    .unwrap();
    let (_repo, findings) = findings(&root);

    let w = only_skip_warning(&findings, &root.join(".secret"));
    assert_eq!(
        w.message,
        "`docs/intent/login/notes-specs.md` leads outside the project or to a hidden path and was not loaded"
    );
}

#[test]
fn a_symlinked_root_hld_is_one_warning() {
    let dir = parent(true);
    let root = dir.path().join("proj");
    schema_2(&root, "");
    symlink(
        dir.path().join("shared/x-specs.md"),
        root.join("docs/high-level-design.md"),
    )
    .unwrap();
    let (repo, findings) = findings(&root);

    let w = only_skip_warning(&findings, &dir.path().join("shared"));
    assert_eq!(
        w.message,
        "`docs/high-level-design.md` leads outside the project or to a hidden path and was not loaded"
    );
    assert!(repo.root_hld.is_none());
}

#[test]
fn a_schema_1_listed_link_that_is_also_walked_is_one_warning() {
    let dir = parent(true);
    let root = dir.path().join("proj");
    schema_1(&root, &["docs/specs/listed.md"]);
    symlink(
        dir.path().join("shared/x-specs.md"),
        root.join("docs/specs/listed.md"),
    )
    .unwrap();
    let (_repo, findings) = findings(&root);

    let w = only_skip_warning(&findings, &dir.path().join("shared"));
    assert_eq!(
        w.message,
        "`docs/specs/listed.md` leads outside the project or to a hidden path and was not loaded"
    );
}

#[test]
fn a_schema_1_listed_link_outside_the_walked_folder_is_one_warning() {
    let dir = parent(true);
    let root = dir.path().join("proj");
    schema_1(&root, &["docs/shared/listed.md"]);
    fs::create_dir_all(root.join("docs/shared")).unwrap();
    symlink(
        dir.path().join("shared/x-specs.md"),
        root.join("docs/shared/listed.md"),
    )
    .unwrap();
    let (_repo, findings) = findings(&root);

    let w = only_skip_warning(&findings, &dir.path().join("shared"));
    assert_eq!(
        w.message,
        "arrow `docs/arrows/auth.md` lists `docs/shared/listed.md`, which leads outside the project \
or to a hidden path; it was not loaded"
    );
}

#[test]
fn hidden_entries_are_skipped_without_a_word() {
    let dir = parent(true);
    let root = dir.path().join("proj");
    schema_2(&root, "");
    write(
        &root,
        "docs/intent/.archive/old/old-specs.md",
        "- [x] **OLD-001**: The system shall be old.\n",
    );
    write(
        &root,
        "docs/intent/login/.x-specs.md",
        "- [x] **LOGIN-002**: The system shall hide.\n",
    );
    symlink(dir.path().join("shared"), root.join("docs/intent/.old")).unwrap();
    let (repo, findings) = findings(&root);

    assert!(repo.skipped.is_empty(), "{:?}", repo.skipped);
    assert!(of(&findings, CheckId::Schema).is_empty(), "{findings:#?}");
    let ids: Vec<String> = repo
        .specs
        .iter()
        .flat_map(|f| &f.specs)
        .map(|l| l.id.to_string())
        .collect();
    assert_eq!(ids, vec!["LOGIN-001"]);
}

#[test]
fn a_missing_in_project_reference_is_still_reference_coherence() {
    let dir = parent(false);
    let root = dir.path().join("proj");
    schema_1(&root, &["docs/specs/auth-specs.md", "docs/specs/gone.md"]);
    let (repo, findings) = findings(&root);

    assert!(repo.skipped.is_empty(), "{:?}", repo.skipped);
    assert!(of(&findings, CheckId::Schema).is_empty(), "{findings:#?}");
    let refs = of(&findings, CheckId::ReferenceCoherence);
    assert_eq!(refs.len(), 1, "{findings:#?}");
    assert_eq!(
        refs[0].message,
        "arrow `docs/arrows/auth.md` cites missing EARS reference `docs/specs/gone.md`"
    );
}

#[test]
fn a_symlinked_walk_root_is_one_warning() {
    let dir = parent(false);
    let root = dir.path().join("proj");
    schema_2(&root, "");
    fs::remove_dir_all(root.join("docs/intent")).unwrap();
    write(
        dir.path(),
        "outside/login/login-specs.md",
        &format!("- [x] **X-001**: {SECRET}\n"),
    );
    symlink(dir.path().join("outside"), root.join("docs/intent")).unwrap();
    let (repo, findings) = findings(&root);

    let w = only_skip_warning(&findings, &dir.path().join("outside"));
    assert_eq!(
        w.message,
        "`docs/intent` leads outside the project or to a hidden path and was not loaded"
    );
    assert_eq!(repo.specs, Vec::new());
}

/// Every finding's text, for comparing two runs that differ only outside.
fn shown(findings: &[Finding]) -> Vec<String> {
    findings
        .iter()
        .filter(|f| matches!(f.check, CheckId::Schema | CheckId::ReferenceCoherence))
        .map(text)
        .collect()
}

#[test]
fn a_listed_link_reads_the_same_whether_or_not_its_target_exists() {
    for listed in ["docs/specs/listed.md", "docs/shared/listed.md"] {
        let mut runs = Vec::new();
        for outside_exists in [true, false] {
            let dir = parent(outside_exists);
            let root = dir.path().join("proj");
            schema_1(&root, &[listed]);
            let link = root.join(listed);
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            symlink(dir.path().join("shared/x-specs.md"), &link).unwrap();
            let (_repo, findings) = findings(&root);
            only_skip_warning(&findings, &dir.path().join("shared"));
            assert!(
                of(&findings, CheckId::ReferenceCoherence).is_empty(),
                "{findings:#?}"
            );
            runs.push(shown(&findings));
        }
        assert_eq!(runs[0], runs[1], "{listed}");
    }
}

#[test]
fn a_reference_through_a_linked_folder_reads_the_same_whether_or_not_it_exists() {
    let mut runs = Vec::new();
    for outside_exists in [true, false] {
        let dir = parent(outside_exists);
        let root = dir.path().join("proj");
        schema_1(&root, &["docs/shared/x-specs.md"]);
        fs::create_dir_all(dir.path().join("shared")).unwrap();
        symlink(dir.path().join("shared"), root.join("docs/shared")).unwrap();
        let (_repo, findings) = findings(&root);
        let w = only_skip_warning(&findings, &dir.path().join("shared"));
        assert_eq!(
            w.message,
            "arrow `docs/arrows/auth.md` lists `docs/shared/x-specs.md`, which leads outside the \
project or to a hidden path; it was not loaded"
        );
        assert!(
            of(&findings, CheckId::ReferenceCoherence).is_empty(),
            "{findings:#?}"
        );
        runs.push(shown(&findings));
    }
    assert_eq!(runs[0], runs[1]);
}

#[test]
fn an_absolute_outside_reference_reads_the_same_whether_or_not_it_exists() {
    let mut runs = Vec::new();
    for outside_exists in [true, false] {
        let dir = parent(outside_exists);
        let root = dir.path().join("proj");
        // The same text in both runs: the bullet names a fixed outside path,
        // which exists only in the first.
        let outside =
            std::env::temp_dir().join(format!("lid-208-{}/x-specs.md", std::process::id()));
        if outside_exists {
            write(Path::new("/"), outside.to_str().unwrap(), SECRET);
        } else {
            let _ = fs::remove_dir_all(outside.parent().unwrap());
        }
        schema_2(&root, &format!("### HLD\n- {}\n", outside.display()));
        let (repo, findings) = findings(&root);
        assert_eq!(repo.skipped.len(), 1, "{:?}", repo.skipped);
        assert!(
            of(&findings, CheckId::ReferenceCoherence).is_empty(),
            "{findings:#?}"
        );
        runs.push(shown(&findings));
    }
    assert_eq!(runs[0], runs[1]);
}

#[test]
fn tests_and_code_references_outside_are_still_checked_for_existence() {
    let dir = parent(false);
    let root = dir.path().join("proj");
    schema_1(&root, &["docs/specs/auth-specs.md"]);
    write(
        &root,
        "docs/arrows/auth.md",
        "# auth\n\n## References\n\n### EARS\n- docs/specs/auth-specs.md\n\n### Tests\n- ../shared/t.rs\n\n### Code\n- ../shared/c.rs\n",
    );
    let (repo, findings) = findings(&root);

    assert!(repo.skipped.is_empty(), "{:?}", repo.skipped);
    assert!(of(&findings, CheckId::Schema).is_empty(), "{findings:#?}");
    let missing: Vec<&str> = of(&findings, CheckId::ReferenceCoherence)
        .iter()
        .map(|f| f.message.as_str())
        .collect();
    assert_eq!(
        missing,
        vec![
            "arrow `docs/arrows/auth.md` cites missing Tests reference `../shared/t.rs`",
            "arrow `docs/arrows/auth.md` cites missing Code reference `../shared/c.rs`",
        ]
    );
}

#[test]
fn symlinked_walk_roots_are_one_warning_each() {
    let dir = parent(true);
    let root = dir.path().join("proj");
    schema_1(&root, &["docs/specs/auth-specs.md"]);
    fs::create_dir_all(dir.path().join("elsewhere")).unwrap();
    symlink(dir.path().join("elsewhere"), root.join("docs/decisions")).unwrap();
    symlink(dir.path().join("elsewhere"), root.join("docs/llds")).unwrap();
    let (repo, findings) = findings(&root);

    assert_eq!(
        repo.skipped,
        vec![
            Skipped::Link {
                path: repo.root.join("docs/decisions"),
            },
            Skipped::Link {
                path: repo.root.join("docs/llds"),
            },
        ]
    );
    assert_eq!(of(&findings, CheckId::Schema).len(), 2, "{findings:#?}");
    assert!(repo.decision_docs.is_empty() && repo.llds.is_empty());
}

#[test]
fn the_same_outside_reference_twice_in_one_doc_is_one_warning() {
    let dir = parent(false);
    let root = dir.path().join("proj");
    schema_2(
        &root,
        "### HLD\n- ../shared/x.md\n\n### LLD\n- ../shared/x.md\n",
    );
    write(
        &root,
        "docs/arrows/index.yaml",
        "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n  other:\n    status: MAPPED\n    detail: other.md\n",
    );
    write(
        &root,
        "docs/arrows/other.md",
        "# other\n\n## References\n\n### EARS\n- ../shared/x.md\n",
    );
    let (repo, _findings) = findings(&root);

    let docs: Vec<&Path> = repo
        .skipped
        .iter()
        .map(|s| match s {
            Skipped::Reference { arrow_doc, .. } => arrow_doc.as_path(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        docs,
        vec![
            repo.root.join("docs/arrows/auth.md"),
            repo.root.join("docs/arrows/other.md"),
        ]
    );
}

#[test]
fn links_that_could_never_load_are_not_reported() {
    let dir = parent(true);
    let root = dir.path().join("proj");
    schema_2(&root, "");
    let secret = dir.path().join("shared/x-specs.md");
    for name in ["diagram.svg", "README.md", "_notes.md"] {
        symlink(&secret, root.join("docs/intent/login").join(name)).unwrap();
    }
    let (repo, _findings) = findings(&root);
    assert!(repo.skipped.is_empty(), "{:?}", repo.skipped);
}
