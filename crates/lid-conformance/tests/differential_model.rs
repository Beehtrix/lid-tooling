//! Reference model vs lid-core on generated projects.
//!
//! A disagreement is either a model error (fix the model and record why in
//! the findings ledger) or a lid-core bug (add an example test that pins it).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lid_conformance::generate::{Layout, arb_layout, arb_project, write_project_in};
use lid_conformance::model::{MODEL_CHECKS, Model};
use lid_conformance::norm::{bag, diff, only};
use lid_conformance::surfaces;
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(
        std::env::var("LID_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(256)
    ))]

    // @spec CORE-001, CORE-002, CORE-003, CORE-004, CORE-005, CORE-006, CORE-014, CORE-015, CORE-017
    #[test]
    fn model_and_core_agree(project in arb_project(), layout in arb_layout()) {
        let dir = tempfile::tempdir().unwrap();
        write_project_in(dir.path(), &project, layout);
        let expected = bag(Model::load(dir.path()).findings());
        let actual = only(&surfaces::core::findings(dir.path()), &MODEL_CHECKS);
        prop_assert!(
            expected == actual,
            "model and lid-core disagree:\n{}",
            diff("model", &expected, "lid-core", &actual)
        );
    }
}

// @spec CORE-032
#[test]
fn model_and_core_agree_on_a_schema_1_project() {
    use lid_conformance::generate::write;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "docs/arrows/index.yaml",
        "schema_version: 1\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n    blocks: [billing]\n  billing:\n    status: MAPPED\n    detail: billing.md\n    blocks: [auth]\n",
    );
    write(
        root,
        "docs/arrows/auth.md",
        "# auth\n\n## References\n\n### LLD\n- docs/llds/auth.md (the design)\n\n### EARS\n- docs/specs/auth.md\n- `docs/extra/extra-specs.md` — listed only here\n\n## Notes\n\n### EARS\n- docs/notes/outside.md\n",
    );
    write(
        root,
        "docs/arrows/billing.md",
        "# billing\n\n## References\n\n### LLD\n- docs/design/billing.md §Overview\n",
    );
    write(root, "docs/llds/auth.md", "# Auth design\n");
    write(
        root,
        "docs/design/billing.md",
        "# Billing design\n\n## Decisions & Alternatives\n\n| Decision | Chosen | Alternatives | Rationale |\n| --- | --- | --- | --- |\n",
    );
    write(
        root,
        "docs/specs/auth.md",
        "---\nprefix: AUTH\n---\n\n# auth\n\n- [x] **AUTH-001**: The system shall log in.\n- [ ] **AUTH-002**: The system shall log out.\n- [x] **BILL-001**: The system shall bill.\n- [x] AUTH-003: not bold\n",
    );
    write(
        root,
        "docs/extra/extra-specs.md",
        "# extra\n\n- [x] **AUTH-001**: Again.\n",
    );
    write(
        root,
        "docs/specs/README.md",
        "- [x] **AUTH-009**: not a spec file\n",
    );
    write(
        root,
        "docs/llds/readme.md",
        "# not a design doc in any case\n",
    );
    write(
        root,
        "docs/notes/outside.md",
        "- [x] **AUTH-007**: listed outside References\n",
    );
    write(
        root,
        "tests/auth.rs",
        "// @spec AUTH-001, AUTH-002, AUTH-404\n",
    );

    let model = Model::load(root);
    let mut files: Vec<&str> = model.spec_files.iter().map(|f| f.rel.as_str()).collect();
    files.sort_unstable();
    assert_eq!(files, ["docs/extra/extra-specs.md", "docs/specs/auth.md"]);
    assert_eq!(model.design_docs.len(), 2, "{:?}", model.design_docs);
    let expected = bag(model.findings());
    let actual = only(&surfaces::core::findings(root), &MODEL_CHECKS);
    let checks: std::collections::BTreeSet<&str> =
        expected.keys().map(|(c, ..)| c.as_str()).collect();
    assert_eq!(
        checks,
        [
            "coverage",
            "dag",
            "lld-decisions",
            "reverse-orphan",
            "spec-id-format",
            "spec-status-counts"
        ]
        .into(),
        "the fixture should trip every check but path-coherent-prefix"
    );
    assert!(
        expected == actual,
        "model and lid-core disagree:\n{}",
        diff("model", &expected, "lid-core", &actual)
    );
}

/// The string-carry rule: an `@spec` inside a `"…"` string that spans lines
/// is not a citation, a `'"'` char literal opens no string, and a comment
/// after the string closes cites. The model and lid-core must both see the
/// one citation, on line 7.
// @spec CORE-018
#[test]
fn model_and_core_agree_on_a_string_spanning_lines() {
    use lid_conformance::generate::{
        Decisions, Declared, Form, GenCitation, GenProject, GenSeg, GenSpec, Site, Status,
    };
    use lid_conformance::model::Kind;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let project = GenProject {
        segs: vec![GenSeg {
            pool: 1,
            declared: Declared::Derived,
            decisions: Decisions::Rows,
            specs: vec![GenSpec {
                prefix_of: 1,
                number: 1,
                status: Status::Implemented,
                section: 0,
                form: Form::Proper,
            }],
        }],
        blocks: vec![],
        citations: vec![GenCitation {
            prefix_of: 1,
            number: 1,
            site: Site::MultiLineString,
            also: None,
        }],
    };
    write_project_in(root, &project, Layout::Tree);
    let model = Model::load(root);
    let cited: Vec<(&str, usize, Kind)> = model
        .citations
        .iter()
        .map(|c| (c.file.as_str(), c.line, c.kind))
        .collect();
    assert_eq!(cited, [("tests/m0.rs", 7, Kind::Test)]);
    let repo = lid_core::LidRepo::discover(root).unwrap();
    let core: Vec<(String, usize)> = repo
        .citations
        .iter()
        .map(|c| {
            let file = c.file.to_string_lossy();
            (lid_conformance::norm::rel(&repo.root, &file), c.line)
        })
        .collect();
    assert_eq!(core, [("tests/m0.rs".to_owned(), 7)]);
    let expected = bag(model.findings());
    let actual = only(&surfaces::core::findings(root), &MODEL_CHECKS);
    assert!(
        expected == actual,
        "model and lid-core disagree:\n{}",
        diff("model", &expected, "lid-core", &actual)
    );
}

/// Citations the generator does not write: an ID with punctuation glued to
/// it (`@spec WEB-003: …`, cited, the punctuation ends the list) and a
/// `.tsx` file, which is code with `//` comments.
// @spec CORE-005
#[test]
fn model_and_core_agree_on_glued_punctuation_and_tsx() {
    use lid_conformance::generate::write;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "docs/arrows/index.yaml",
        "schema_version: 1\narrows:\n  web:\n    status: MAPPED\n    detail: web.md\n",
    );
    write(root, "docs/arrows/web.md", "# web\n");
    write(
        root,
        "docs/specs/web.md",
        "---\nprefix: WEB\n---\n\n# web\n\n- [x] **WEB-001**: The page shall load.\n- [x] **WEB-002**: The page shall edit.\n",
    );
    write(
        root,
        "src/app/clubs/[id]/page.tsx",
        "export default function Page() {\n  const u = 'http://x'; // @spec WEB-001: loads\n  // @spec WEB-002, WEB-404\n  return <p>Don't edit</p>; // @spec WEB-405: in a string\n}\n",
    );
    write(
        root,
        "src/main.rs",
        "// @spec WEB-003: exec surfaces errors\n// @spec WEB-001. WEB-405 is prose\nfn main() {}\n",
    );

    let expected = bag(Model::load(root).findings());
    let actual = only(&surfaces::core::findings(root), &MODEL_CHECKS);
    let orphans: Vec<(&str, usize)> = expected
        .keys()
        .filter(|(c, ..)| c == "reverse-orphan")
        .map(|(_, _, p, l)| (p.as_deref().unwrap(), l.unwrap()))
        .collect();
    assert_eq!(
        orphans,
        [("src/app/clubs/[id]/page.tsx", 3), ("src/main.rs", 1)],
        "{expected:?}"
    );
    assert!(
        expected == actual,
        "model and lid-core disagree:\n{}",
        diff("model", &expected, "lid-core", &actual)
    );
}

/// project-layout.md §Spec lines: a label that is not a valid spec line is
/// meant as an ID only when it ends in an all-digit segment or starts with
/// the file's prefix; task labels are ordinary text.
// @spec CORE-002, CORE-035
#[test]
fn model_and_core_agree_on_which_labels_are_meant_as_spec_ids() {
    use lid_conformance::generate::write;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "docs/arrows/index.yaml",
        "schema_version: 2\narrows: {}\n",
    );
    write(
        root,
        "docs/intent/core/core-specs.md",
        "# core\n\n- [x] **CORE-001**: The system shall run.\n\
         - [x] **CORE-ABC**: typo'd ID.\n\
         - [ ] **TODO-NEXT**: a task.\n\
         - [ ] **e2e-tests**: a task.\n\
         - [ ] **h2-upgrade**: a task.\n\
         * [x] **CORE-ABC**: star bullet.\n\
         - [x] **utf-8**: numeric tail.\n\
         - [x] **core-abc**: lower case.\n",
    );
    let model = Model::load(root);
    let expected = bag(model.findings());
    let actual = only(&surfaces::core::findings(root), &MODEL_CHECKS);
    let lines: Vec<Option<usize>> = expected
        .keys()
        .filter(|(c, s, ..)| c == "spec-id-format" && s == "error")
        .map(|(.., line)| *line)
        .collect();
    assert_eq!(lines, [Some(4), Some(8), Some(9), Some(10)]);
    assert!(
        expected == actual,
        "model and lid-core disagree:\n{}",
        diff("model", &expected, "lid-core", &actual)
    );
}

/// Guards against a vacuous oracle: over many generated projects, every
/// check the model covers must fire at least once.
#[test]
fn generator_exercises_every_modelled_check() {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::deterministic();
    let mut seen = std::collections::BTreeMap::<String, usize>::new();
    for i in 0..400 {
        let project = arb_project().new_tree(&mut runner).unwrap().current();
        let dir = tempfile::tempdir().unwrap();
        let layout = if i % 2 == 0 {
            Layout::Tree
        } else {
            Layout::Flat
        };
        write_project_in(dir.path(), &project, layout);
        let model = Model::load(dir.path());
        assert_eq!(model.schema, if layout == Layout::Flat { 1 } else { 2 });
        let n_specs = project.segs.len();
        assert_eq!(
            model.spec_files.len(),
            n_specs,
            "{layout:?}: a specs file per segment"
        );
        assert_eq!(
            model.design_docs.len(),
            n_specs,
            "{layout:?}: a design doc per segment"
        );
        for ((check, sev, ..), n) in bag(model.findings()) {
            *seen.entry(format!("{layout:?} {check}/{sev}")).or_default() += n;
        }
        if project.seg_by_pool(6).is_some() {
            // `gateway`: in the flat layout, found only through its arrow doc.
            *seen
                .entry(format!("{layout:?} nested segment"))
                .or_default() += 1;
        }
    }
    eprintln!("finding mix over 400 projects: {seen:#?}");
    assert!(
        !seen
            .keys()
            .any(|k| k.starts_with("Flat path-coherent-prefix")),
        "schema 1 has no path-derived prefix"
    );
    for want in [
        "nested segment",
        "spec-id-format/error",
        "spec-id-format/warning",
        "coverage/warning",
        "reverse-orphan/error",
        "spec-status-counts/warning",
        "dag/error",
        "path-coherent-prefix/warning",
        "lld-decisions/warning",
        "lld-decisions/info",
    ] {
        for layout in ["Tree", "Flat"] {
            if layout == "Flat" && want.starts_with("path-coherent-prefix") {
                continue;
            }
            let key = format!("{layout} {want}");
            assert!(seen.contains_key(&key), "generator never produced {key}");
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(
        std::env::var("LID_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(256)
    ))]

    // @spec CLI-016
    #[test]
    fn model_and_core_agree_on_impact(project in arb_project(), layout in arb_layout(), transitive in any::<bool>(), pick in any::<prop::sample::Index>()) {
        let dir = tempfile::tempdir().unwrap();
        write_project_in(dir.path(), &project, layout);
        let model = Model::load(dir.path());
        let repo = lid_core::LidRepo::discover(dir.path()).unwrap();
        let all = Model::all_files(dir.path());
        // Every file on its own, then a batch of all files, plus a missing one.
        let mut batches: Vec<Vec<String>> = all.iter().map(|f| vec![f.clone()]).collect();
        let mut batch = all.clone();
        batch.push("no/such/file.rs".to_owned());
        let shift = pick.index(batch.len());
        batch.rotate_left(shift);
        batches.push(batch);
        for files in batches {
            let expected = model.impact(&files, transitive);
            let paths: Vec<std::path::PathBuf> = files.iter().map(std::path::PathBuf::from).collect();
            let actual = serde_json::to_value(repo.impact(&paths, transitive)).unwrap();
            prop_assert!(expected == actual, "impact of {files:?} (transitive={transitive}):\nmodel:    {expected}\nlid-core: {actual}");
        }
    }
}

/// Guards the impact property against a vacuous generator: every kind of
/// mapping must occur across generated projects.
#[test]
fn generator_exercises_every_impact_case() {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::deterministic();
    let mut seen = std::collections::BTreeMap::<&str, usize>::new();
    for i in 0..400 {
        let project = arb_project().new_tree(&mut runner).unwrap().current();
        let dir = tempfile::tempdir().unwrap();
        let layout = if i % 2 == 0 {
            Layout::Tree
        } else {
            Layout::Flat
        };
        write_project_in(dir.path(), &project, layout);
        let model = Model::load(dir.path());
        for f in Model::all_files(dir.path()) {
            let one = model.impact(std::slice::from_ref(&f), false);
            let all = model.impact(std::slice::from_ref(&f), true);
            let n = |v: &serde_json::Value, k: &str| v[k].as_array().unwrap().len();
            let mut hit = |k| *seen.entry(k).or_default() += 1;
            if n(&one, "unmapped") > 0 {
                hit("unmapped");
            }
            if n(&one, "specs") > 0 && !f.starts_with("docs/") {
                hit("cited specs");
            }
            if n(&one, "specs") > 0 && f.starts_with("docs/") && n(&one, "segments") > 0 {
                hit(if layout == Layout::Flat {
                    "defined specs (flat)"
                } else {
                    "defined specs"
                });
            }
            if n(&one, "specs") == 0 && n(&one, "segments") > 0 {
                hit("segment only (design/arrow doc)");
            }
            if n(&one, "dependents") > 0 {
                hit("one-hop dependents");
            }
            if n(&all, "dependents") > n(&one, "dependents") {
                hit("transitive adds dependents");
            }
            if n(&one, "specs") > 0 && n(&one, "segments") == 0 {
                hit("undefined spec, no segment");
            }
            let listers: Vec<&str> = model
                .listed
                .iter()
                .filter(|(_, files)| files.contains(&f))
                .map(|(seg, _)| seg.as_str())
                .collect();
            let segments: std::collections::BTreeSet<&str> = one["segments"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(serde_json::Value::as_str)
                .collect();
            if listers.len() > 1 && listers.iter().all(|s| segments.contains(s)) {
                hit("shared listing (flat)");
            }
        }
    }
    eprintln!("impact mix over 200 projects: {seen:#?}");
    for want in [
        "unmapped",
        "cited specs",
        "defined specs",
        "defined specs (flat)",
        "segment only (design/arrow doc)",
        "one-hop dependents",
        "transitive adds dependents",
        "undefined spec, no segment",
        "shared listing (flat)",
    ] {
        assert!(seen.contains_key(want), "generator never produced: {want}");
    }
}
