//! `lid_core::query`: spec queries, references and impact on a small project
//! with prefix-sharing segments (`task` / `task-tracker`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use lid_core::model::spec::SpecStatus;
use lid_core::query::{QueryError, SpecQuery};
use lid_core::{LidRepo, SpecId};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// `task` blocks `report`; `task-tracker` has a child `tracker-ui`.
fn project() -> (tempfile::TempDir, LidRepo) {
    let dir = tempfile::tempdir().unwrap();
    let r = dir.path();
    write(
        r,
        "docs/arrows/index.yaml",
        "schema_version: 2\narrows:\n  task:\n    status: MAPPED\n    detail: task/overview.md\n    blocks: [report]\n  task-tracker:\n    status: MAPPED\n    detail: task-tracker/overview.md\n    children: [tracker-ui]\n  tracker-ui:\n    status: MAPPED\n    detail: tracker-ui/overview.md\n    parent: task-tracker\n  report:\n    status: MAPPED\n    detail: report/overview.md\n    blocks: [archive]\n  archive:\n    status: MAPPED\n    detail: archive/overview.md\n",
    );
    for seg in ["task", "task-tracker", "tracker-ui", "report", "archive"] {
        write(
            r,
            &format!("docs/arrows/{seg}/overview.md"),
            &format!("# {seg}\n"),
        );
    }
    write(
        r,
        "docs/intent/task/task-specs.md",
        "# task\n\n- [x] **TASK-001**: a.\n- [ ] **TASK-002**: b.\n",
    );
    write(r, "docs/intent/task/task-design.md", "# task design\n");
    write(
        r,
        "docs/intent/task-tracker/task-tracker-specs.md",
        "# tt\n\n- [ ] **TASK-TRACKER-001**: c.\n- [D] **TASK-TRACKER-002**: d.\n",
    );
    write(
        r,
        "tests/t.rs",
        "// @spec TASK-001\n// @spec TASK-TRACKER-001\n",
    );
    write(r, "src/a.rs", "// @spec TASK-001\n");
    write(
        r,
        "src/raw.rs",
        "let s = r#\"let x = \"// @spec TASK-002\";\"#;\n",
    );
    write(r, "src/ghost.rs", "// @spec TASK-404\n");
    write(r, "README.md", "# readme\n");
    let repo = LidRepo::discover(r).unwrap();
    (dir, repo)
}

fn ids(q: &SpecQuery, repo: &LidRepo) -> Vec<String> {
    repo.specs_matching(q)
        .unwrap()
        .iter()
        .map(|h| h.spec.id.to_string())
        .collect()
}

fn id(s: &str) -> SpecId {
    SpecId::parse(s).unwrap()
}

#[test]
fn prefix_matches_the_whole_prefix() {
    let (_d, repo) = project();
    let q = SpecQuery {
        prefix: Some("TASK".into()),
        ..Default::default()
    };
    assert_eq!(ids(&q, &repo), ["TASK-001", "TASK-002"]);
    let q = SpecQuery {
        prefix: Some("TASK-TRACKER".into()),
        ..Default::default()
    };
    assert_eq!(ids(&q, &repo), ["TASK-TRACKER-001", "TASK-TRACKER-002"]);
}

#[test]
fn segment_and_status_combine() {
    let (_d, repo) = project();
    let q = SpecQuery {
        segment: Some("task".into()),
        status: Some(SpecStatus::Open),
        ..Default::default()
    };
    assert_eq!(ids(&q, &repo), ["TASK-002"]);
    for (status, want) in [
        (SpecStatus::Implemented, vec!["TASK-001"]),
        (SpecStatus::Open, vec!["TASK-002", "TASK-TRACKER-001"]),
        (SpecStatus::Deferred, vec!["TASK-TRACKER-002"]),
    ] {
        let q = SpecQuery {
            status: Some(status),
            ..Default::default()
        };
        assert_eq!(ids(&q, &repo), want, "{status}");
    }
}

#[test]
fn ids_select_and_must_be_defined() {
    let (_d, repo) = project();
    let q = SpecQuery {
        ids: vec![id("TASK-TRACKER-002"), id("TASK-001")],
        ..Default::default()
    };
    assert_eq!(ids(&q, &repo), ["TASK-001", "TASK-TRACKER-002"]);
    let q = SpecQuery {
        ids: vec![id("TASK-999")],
        ..Default::default()
    };
    assert_eq!(
        repo.specs_matching(&q).unwrap_err(),
        QueryError::UnknownSpec("TASK-999".into())
    );
}

#[test]
fn unknown_segment_is_an_error() {
    let (_d, repo) = project();
    let q = SpecQuery {
        segment: Some("tsak".into()),
        ..Default::default()
    };
    assert_eq!(
        repo.specs_matching(&q).unwrap_err(),
        QueryError::UnknownSegment("tsak".into())
    );
}

#[test]
fn a_segment_without_a_specs_file_is_an_error_not_an_empty_answer() {
    let (_d, repo) = project();
    let q = SpecQuery {
        segment: Some("report".into()),
        ..Default::default()
    };
    assert_eq!(
        repo.specs_matching(&q).unwrap_err(),
        QueryError::NoSpecsFile("report".into())
    );
}

#[test]
fn references_skip_raw_strings_and_report_both_kinds() {
    let (_d, repo) = project();
    let refs = repo.references(&[id("TASK-001")]);
    let kinds: Vec<String> = refs.iter().map(|c| c.kind.to_string()).collect();
    assert_eq!(refs.len(), 2, "{refs:?}");
    assert!(
        kinds.contains(&"code".into()) && kinds.contains(&"test".into()),
        "{kinds:?}"
    );
    assert!(
        repo.references(&[id("TASK-002")]).is_empty(),
        "raw-string fixture was cited"
    );
    assert_eq!(repo.references(&[id("TASK-404")]).len(), 1);
    assert!(!repo.is_defined(&id("TASK-404")));
}

#[test]
fn next_id_is_read_only_and_checks_the_segment() {
    let (_d, repo) = project();
    let (next, file) = repo.next_spec_id_for("task").unwrap();
    assert_eq!(next.as_str(), "TASK-003");
    assert!(file.path.ends_with("task-specs.md"));
    assert_eq!(
        repo.next_spec_id_for("nope").unwrap_err(),
        QueryError::UnknownSegment("nope".into())
    );
    assert_eq!(
        repo.next_spec_id_for("report").unwrap_err(),
        QueryError::NoSpecsFile("report".into())
    );
}

#[test]
fn impact_maps_files_to_specs_segments_and_dependents() {
    let (_d, repo) = project();
    let one = repo.impact(&[PathBuf::from("tests/t.rs")], false);
    assert_eq!(one.files.len(), 1);
    let specs: Vec<String> = one.specs.iter().map(ToString::to_string).collect();
    assert_eq!(specs, ["TASK-001", "TASK-TRACKER-001"]);
    let segs: Vec<&str> = one.segments.iter().map(AsRef::as_ref).collect();
    assert_eq!(segs, ["task", "task-tracker"]);
    let deps: Vec<&str> = one.dependents.iter().map(AsRef::as_ref).collect();
    assert_eq!(
        deps,
        ["report", "tracker-ui"],
        "one hop: blocks and children"
    );

    let all = repo.impact(&[PathBuf::from("tests/t.rs")], true);
    let deps: Vec<&str> = all.dependents.iter().map(AsRef::as_ref).collect();
    assert_eq!(deps, ["archive", "report", "tracker-ui"]);
}

#[test]
fn impact_of_intent_and_arrow_docs_and_unmapped_files() {
    let (dir, repo) = project();
    let abs = dir.path().join("docs/intent/task/task-design.md");
    let imp = repo.impact(
        &[
            abs,
            PathBuf::from("./docs/intent/task-tracker/task-tracker-specs.md"),
            PathBuf::from("docs/arrows/report/overview.md"),
            PathBuf::from("README.md"),
            PathBuf::from("no/such/file.rs"),
        ],
        false,
    );
    let per: Vec<(String, Vec<String>)> = imp
        .files
        .iter()
        .map(|f| {
            (
                f.path.display().to_string(),
                f.segments.iter().map(ToString::to_string).collect(),
            )
        })
        .collect();
    assert_eq!(
        per,
        [
            (
                "docs/intent/task/task-design.md".into(),
                vec!["task".into()]
            ),
            (
                "docs/intent/task-tracker/task-tracker-specs.md".into(),
                vec!["task-tracker".into()]
            ),
            (
                "docs/arrows/report/overview.md".into(),
                vec!["report".into()]
            ),
        ]
    );
    assert_eq!(imp.files[1].specs.len(), 2);
    assert_eq!(
        imp.unmapped,
        [PathBuf::from("README.md"), PathBuf::from("no/such/file.rs")]
    );
}

#[test]
fn impact_of_an_undefined_citation_lists_the_spec_without_a_segment() {
    let (_d, repo) = project();
    let imp = repo.impact(&[PathBuf::from("src/ghost.rs")], false);
    assert_eq!(
        imp.specs
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["TASK-404"]
    );
    assert!(imp.segments.is_empty());
    assert_eq!(imp.unmapped, Vec::<PathBuf>::new());
}

// @spec CLI-016
#[test]
fn impact_in_a_schema_1_project_finds_segments_through_arrow_docs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "docs/arrows/index.yaml",
        "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n    blocks: [billing]\n  billing:\n    status: MAPPED\n    detail: billing.md\n",
    );
    write(
        root,
        "docs/arrows/auth.md",
        "# auth\n\n## References\n\n### LLD\n- docs/llds/auth.md (the design)\n\n### EARS\n- `docs/specs/login.md`\n",
    );
    write(root, "docs/arrows/billing.md", "# billing\n");
    write(root, "docs/llds/auth.md", "# Auth design\n");
    write(
        root,
        "docs/specs/login.md",
        "# login\n\n- [x] **AUTH-001**: The system shall log in.\n",
    );
    write(root, "docs/specs/stray.md", "# stray\n");
    let repo = LidRepo::discover(root).unwrap();
    let imp = repo.impact(
        &[
            PathBuf::from("docs/llds/auth.md"),
            PathBuf::from("docs/specs/login.md"),
            PathBuf::from("docs/specs/stray.md"),
        ],
        false,
    );
    let per: Vec<(String, Vec<String>)> = imp
        .files
        .iter()
        .map(|f| {
            (
                f.path.display().to_string(),
                f.segments.iter().map(ToString::to_string).collect(),
            )
        })
        .collect();
    assert_eq!(
        per,
        [
            ("docs/llds/auth.md".into(), vec!["auth".into()]),
            ("docs/specs/login.md".into(), vec!["auth".into()]),
        ]
    );
    assert_eq!(imp.unmapped, [PathBuf::from("docs/specs/stray.md")]);
    assert_eq!(
        imp.dependents
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["billing"]
    );
}

/// A schema-1 project whose `auth` arrow doc lists nothing: its suffixed
/// specs file and design doc still belong to it by file name.
// @spec CLI-016
#[test]
fn impact_in_a_schema_1_project_maps_an_unlisted_suffixed_specs_file_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "docs/arrows/index.yaml",
        "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
    );
    write(root, "docs/arrows/auth.md", "# auth\n");
    write(
        root,
        "docs/specs/auth-specs.md",
        "# auth\n\n- [x] **AUTH-001**: The system shall log in.\n",
    );
    write(root, "docs/llds/auth-design.md", "# Auth design\n");
    write(root, "src/login.rs", "// @spec AUTH-001\nfn login() {}\n");
    let repo = LidRepo::discover(root).unwrap();
    assert!(repo.segment_spec_file("auth").is_some());
    for file in [
        "docs/specs/auth-specs.md",
        "docs/llds/auth-design.md",
        "src/login.rs",
    ] {
        let imp = repo.impact(&[PathBuf::from(file)], false);
        assert_eq!(
            imp.segments
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["auth"],
            "{file}"
        );
    }
}

/// A schema-1 project whose `auth` arrow doc lists nothing: its unsuffixed
/// `docs/specs/auth.md` and `docs/llds/auth.md` belong to it, as they do
/// for writes.
// @spec CLI-016
#[test]
fn impact_in_a_schema_1_project_maps_an_unlisted_segment_named_specs_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "docs/arrows/index.yaml",
        "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
    );
    write(root, "docs/arrows/auth.md", "# auth\n");
    write(
        root,
        "docs/specs/auth.md",
        "# auth\n\n- [x] **AUTH-001**: The system shall log in.\n",
    );
    write(root, "docs/llds/auth.md", "# Auth design\n");
    write(root, "src/login.rs", "// @spec AUTH-001\nfn login() {}\n");
    let repo = LidRepo::discover(root).unwrap();
    assert!(repo.segment_spec_file("auth").is_some());
    for file in ["docs/specs/auth.md", "docs/llds/auth.md", "src/login.rs"] {
        let imp = repo.impact(&[PathBuf::from(file)], false);
        assert_eq!(
            imp.segments
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["auth"],
            "{file}"
        );
    }
}

/// A note after a bare listed path ends at the path's first space.
// @spec CLI-016
#[test]
fn impact_in_a_schema_1_project_reads_a_bare_listed_path_up_to_its_first_space() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "docs/arrows/index.yaml",
        "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
    );
    write(
        root,
        "docs/arrows/auth.md",
        "# auth\n\n## References\n\n### EARS\n- docs/specs/login.md see the flow\n",
    );
    write(
        root,
        "docs/specs/login.md",
        "# login\n\n- [x] **AUTH-001**: The system shall log in.\n",
    );
    let repo = LidRepo::discover(root).unwrap();
    let imp = repo.impact(&[PathBuf::from("docs/specs/login.md")], false);
    assert_eq!(
        imp.segments
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["auth"]
    );
}

/// A schema-1 project where the `auth` and `billing` arrow docs both list
/// `docs/specs/shared.md` under `### EARS` and `docs/llds/shared.md` under
/// `### LLD`; `report` lists only `docs/specs/billing.md`, which is named
/// after `billing`. `auth` blocks `report` and `billing` blocks `archive`.
fn shared_listing_project() -> (tempfile::TempDir, LidRepo) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "docs/arrows/index.yaml",
        "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n    blocks: [report]\n  billing:\n    status: MAPPED\n    detail: billing.md\n    blocks: [archive]\n  report:\n    status: MAPPED\n    detail: report.md\n  archive:\n    status: MAPPED\n    detail: archive.md\n",
    );
    let shared =
        "## References\n\n### LLD\n- `docs/llds/shared.md`\n\n### EARS\n- `docs/specs/shared.md`\n";
    write(root, "docs/arrows/auth.md", &format!("# auth\n\n{shared}"));
    write(
        root,
        "docs/arrows/billing.md",
        &format!("# billing\n\n{shared}"),
    );
    write(
        root,
        "docs/arrows/report.md",
        "# report\n\n## References\n\n### EARS\n- docs/specs/billing.md\n",
    );
    write(root, "docs/arrows/archive.md", "# archive\n");
    write(
        root,
        "docs/specs/shared.md",
        "# shared\n\n- [x] **SHARED-001**: The system shall share.\n",
    );
    write(root, "docs/llds/shared.md", "# Shared design\n");
    write(
        root,
        "docs/specs/billing.md",
        "# billing\n\n- [x] **BILL-001**: The system shall bill.\n",
    );
    write(root, "src/share.rs", "// @spec SHARED-001\nfn share() {}\n");
    let repo = LidRepo::discover(root).unwrap();
    (dir, repo)
}

fn impact_segments(repo: &LidRepo, file: &str) -> (Vec<String>, Vec<String>) {
    let imp = repo.impact(&[PathBuf::from(file)], false);
    (
        imp.segments.iter().map(ToString::to_string).collect(),
        imp.dependents.iter().map(ToString::to_string).collect(),
    )
}

// @spec CLI-016
#[test]
fn impact_in_a_schema_1_project_reports_every_segment_listing_a_file() {
    let (_d, repo) = shared_listing_project();
    assert_eq!(
        impact_segments(&repo, "docs/specs/shared.md"),
        (
            vec!["auth".into(), "billing".into()],
            vec!["archive".into(), "report".into()]
        )
    );
}

// @spec CLI-016
#[test]
fn impact_in_a_schema_1_project_reports_every_segment_listing_a_design_doc() {
    let (_d, repo) = shared_listing_project();
    assert_eq!(
        impact_segments(&repo, "docs/llds/shared.md"),
        (
            vec!["auth".into(), "billing".into()],
            vec!["archive".into(), "report".into()]
        )
    );
}

// @spec CLI-016
#[test]
fn impact_of_code_citing_a_spec_in_a_shared_specs_file_reports_every_listing_segment() {
    let (_d, repo) = shared_listing_project();
    assert_eq!(
        impact_segments(&repo, "src/share.rs"),
        (
            vec!["auth".into(), "billing".into()],
            vec!["archive".into(), "report".into()]
        )
    );
}

/// A schema-2 project ignores arrow-doc listings for segment ownership:
/// `task/task-specs.md`, listed by `report`'s arrow doc too, stays `task`'s.
// @spec CLI-016
#[test]
fn impact_in_a_schema_2_project_maps_a_file_two_arrow_docs_list_to_its_own_segment() {
    let (dir, _) = project();
    let listing = "# x\n\n## References\n\n### EARS\n- `docs/intent/task/task-specs.md`\n";
    write(dir.path(), "docs/arrows/task/overview.md", listing);
    write(dir.path(), "docs/arrows/report/overview.md", listing);
    let repo = LidRepo::discover(dir.path()).unwrap();
    assert_eq!(
        impact_segments(&repo, "docs/intent/task/task-specs.md").0,
        ["task"]
    );
}

/// The listing beats the name match: `docs/specs/billing.md`, listed only by
/// `report`, belongs to `report` and not to `billing`.
// @spec CLI-016
#[test]
fn impact_in_a_schema_1_project_prefers_the_listing_segments_over_the_name_match() {
    let (_d, repo) = shared_listing_project();
    assert_eq!(
        impact_segments(&repo, "docs/specs/billing.md"),
        (vec!["report".into()], vec![])
    );
}

#[test]
fn impact_keeps_a_path_that_escapes_the_root_unmapped() {
    let (_d, repo) = project();
    let imp = repo.impact(&[PathBuf::from("../src/a.rs")], false);
    assert!(imp.files.is_empty(), "{:?}", imp.files);
    assert!(imp.specs.is_empty());
    assert_eq!(imp.unmapped, [PathBuf::from("../src/a.rs")]);
}

#[test]
fn impact_follows_blocked_by_edges() {
    let dir = tempfile::tempdir().unwrap();
    let r = dir.path();
    write(
        r,
        "docs/arrows/index.yaml",
        "schema_version: 2\narrows:\n  task:\n    status: MAPPED\n    detail: task/overview.md\n  audit:\n    status: MAPPED\n    detail: audit/overview.md\n    blockedBy: [task]\n  ledger:\n    status: MAPPED\n    detail: ledger/overview.md\n    blockedBy: [audit]\n",
    );
    for seg in ["task", "audit", "ledger"] {
        write(
            r,
            &format!("docs/arrows/{seg}/overview.md"),
            &format!("# {seg}\n"),
        );
    }
    write(
        r,
        "docs/intent/task/task-specs.md",
        "# task\n\n- [x] **TASK-001**: a.\n",
    );
    write(r, "src/a.rs", "// @spec TASK-001\n");
    let repo = LidRepo::discover(r).unwrap();

    let one = repo.impact(&[PathBuf::from("src/a.rs")], false);
    let deps: Vec<&str> = one.dependents.iter().map(AsRef::as_ref).collect();
    assert_eq!(deps, ["audit"], "one hop: audit is blockedBy task");

    let all = repo.impact(&[PathBuf::from("src/a.rs")], true);
    let deps: Vec<&str> = all.dependents.iter().map(AsRef::as_ref).collect();
    assert_eq!(deps, ["audit", "ledger"]);
}
