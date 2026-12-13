//! Shared generator and helpers for the property suites.
//!
//! [`arb_repo`] draws a small LID repo (three segments, spec lines,
//! `@spec` citations in code and test files); [`write_repo`] writes it
//! as a complete layout; [`run_all`] runs every default check, the same
//! pipeline `lidc check` uses.

#![allow(dead_code)] // each test crate uses a subset

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use lid_core::checks::{CheckId, default_checks};
use lid_core::{Finding, LidRepo};
use proptest::prelude::*;
use tempfile::TempDir;

// ── Generated repo model ──────────────────────────────────────────────

/// Segments the generator draws from: `(segment id, spec prefix)`.
pub const SEGMENTS: [(&str, &str); 3] =
    [("core", "CORE"), ("billing", "BILLING"), ("auth", "AUTH")];

#[derive(Debug, Clone, Copy)]
pub enum Status {
    Implemented,
    Open,
    Deferred,
}

impl Status {
    pub fn marker(self) -> char {
        match self {
            Self::Implemented => 'x',
            Self::Open => ' ',
            Self::Deferred => 'D',
        }
    }
}

/// One spec line: which segment's specs file it lives in, its number
/// (so `CORE-007`), and its status. Two specs with the same segment and
/// number are a duplicate definition.
#[derive(Debug, Clone)]
pub struct GenSpec {
    pub segment: usize,
    pub number: u16,
    pub status: Status,
}

impl GenSpec {
    pub fn id(&self) -> String {
        spec_id(self.segment, self.number)
    }
}

pub fn spec_id(segment: usize, number: u16) -> String {
    format!("{}-{number:03}", SEGMENTS[segment].1)
}

/// Where a citation lives. The file names exercise the classifier's
/// directory rule (`tests/`) and its filename rules (`_test.`, `test_`).
#[derive(Debug, Clone, Copy)]
pub enum Site {
    /// `src/<n>.rs`: Code.
    Code,
    /// `tests/<n>.rs`: Test by directory.
    TestDir,
    /// `src/<n>_test.go`: Test by filename.
    TestSuffix,
    /// `pytests/test_<n>.py`: Test by filename prefix.
    TestPrefix,
}

impl Site {
    pub fn is_test(self) -> bool {
        !matches!(self, Self::Code)
    }

    pub fn file(self, n: usize) -> (String, &'static str) {
        match self {
            Self::Code => (format!("src/c{n}.rs"), "//"),
            Self::TestDir => (format!("tests/t{n}.rs"), "//"),
            Self::TestSuffix => (format!("src/g{n}_test.go"), "//"),
            Self::TestPrefix => (format!("pytests/test_p{n}.py"), "#"),
        }
    }
}

/// One `@spec` citation. `target` names a spec ID by segment and
/// number; it may or may not be defined, which exercises
/// `reverse-orphan`.
#[derive(Debug, Clone)]
pub struct GenCitation {
    pub segment: usize,
    pub number: u16,
    pub site: Site,
}

#[derive(Debug, Clone)]
pub struct GenRepo {
    pub specs: Vec<GenSpec>,
    pub citations: Vec<GenCitation>,
}

impl GenRepo {
    pub fn defined_ids(&self) -> BTreeSet<String> {
        self.specs.iter().map(GenSpec::id).collect()
    }
}

pub fn arb_status() -> impl Strategy<Value = Status> {
    prop_oneof![
        Just(Status::Implemented),
        Just(Status::Open),
        Just(Status::Deferred)
    ]
}

pub fn arb_site() -> impl Strategy<Value = Site> {
    prop_oneof![
        Just(Site::Code),
        Just(Site::TestDir),
        Just(Site::TestSuffix),
        Just(Site::TestPrefix)
    ]
}

/// Numbers are drawn from a small range so that duplicate definitions
/// and citations that hit a defined spec are both common.
pub fn arb_repo() -> impl Strategy<Value = GenRepo> {
    let spec =
        (0..SEGMENTS.len(), 1u16..8, arb_status()).prop_map(|(segment, number, status)| GenSpec {
            segment,
            number,
            status,
        });
    let citation =
        (0..SEGMENTS.len(), 1u16..10, arb_site()).prop_map(|(segment, number, site)| GenCitation {
            segment,
            number,
            site,
        });
    (
        prop::collection::vec(spec, 0..10),
        prop::collection::vec(citation, 0..10),
    )
        .prop_map(|(specs, citations)| GenRepo { specs, citations })
}

// ── Writing a generated repo to disk ──────────────────────────────────

pub fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

pub fn specs_rel(segment: usize) -> String {
    let seg = SEGMENTS[segment].0;
    format!("docs/intent/{seg}/{seg}-specs.md")
}

/// Header written above the spec lines; spec lines start on the line
/// after it. The `lidc init` scaffold's header plus one blank line.
pub fn specs_header(segment: usize) -> String {
    format!(
        "---\nprefix: {}\n---\n\n# {} specs\n\n",
        SEGMENTS[segment].1, SEGMENTS[segment].0
    )
}

/// Write `repo` as a complete LID layout under `root`. Every segment
/// gets an index entry, an arrow doc, a design doc and a specs file,
/// even when it has no specs, so the layout itself is always coherent.
pub fn write_repo(root: &Path, repo: &GenRepo) {
    let mut index = String::from("schema_version: 2\narrows:\n");
    for (seg, _) in SEGMENTS {
        writeln!(
            index,
            "  {seg}:\n    status: UNMAPPED\n    detail: {seg}/overview.md"
        )
        .unwrap();
        write(
            root,
            &format!("docs/arrows/{seg}/overview.md"),
            &format!(
                "# {seg}\n\n## Overview\n\n## References\n\n### LLD\n- `docs/intent/{seg}/{seg}-design.md`\n\n### EARS\n- `docs/intent/{seg}/{seg}-specs.md`\n"
            ),
        );
        write(
            root,
            &format!("docs/intent/{seg}/{seg}-design.md"),
            &format!("# {seg} design\n\n## Overview\n\n## Decisions\n"),
        );
    }
    write(root, "docs/arrows/index.yaml", &index);

    let mut spec_files: Vec<String> = (0..SEGMENTS.len()).map(specs_header).collect();
    for s in &repo.specs {
        writeln!(
            spec_files[s.segment],
            "- [{}] **{}**: The system shall do thing {}.",
            s.status.marker(),
            s.id(),
            s.number
        )
        .unwrap();
    }
    for (segment, content) in spec_files.iter().enumerate() {
        write(root, &specs_rel(segment), content);
    }

    for (n, c) in repo.citations.iter().enumerate() {
        let (rel, comment) = c.site.file(n);
        let id = spec_id(c.segment, c.number);
        write(
            root,
            &rel,
            &format!("{comment} @spec {id}\n{comment} exercises {id}\n"),
        );
    }
}

// ── Running the checks ────────────────────────────────────────────────

pub fn run_all(repo: &LidRepo) -> Vec<Finding> {
    default_checks().iter().flat_map(|c| c.run(repo)).collect()
}

/// A finding with every absolute path made relative to the repo root,
/// so findings from repos at different locations compare equal.
pub type NormFinding = (String, String, Option<String>, Option<usize>, String);

fn normalize_one(repo: &LidRepo, f: &Finding) -> NormFinding {
    let loc = f.location.as_ref().map(|l| {
        l.path
            .strip_prefix(&repo.root)
            .unwrap_or(&l.path)
            .to_string_lossy()
            .into_owned()
    });
    (
        f.check.as_str().to_owned(),
        f.severity.as_str().to_owned(),
        loc,
        f.location.as_ref().and_then(|l| l.line),
        f.message
            .replace(repo.root.to_string_lossy().as_ref(), "<root>"),
    )
}

pub fn normalize(repo: &LidRepo, findings: &[Finding]) -> BTreeSet<NormFinding> {
    findings.iter().map(|f| normalize_one(repo, f)).collect()
}

pub fn findings_of(findings: &[Finding], check: CheckId) -> Vec<&Finding> {
    findings.iter().filter(|f| f.check == check).collect()
}

pub fn config() -> ProptestConfig {
    // Every case writes a repo to disk; 64 cases keeps the suite fast
    // while still exploring well past the hand-written fixtures.
    ProptestConfig::with_cases(64)
}

/// Each generated spec paired with the 1-based line it is written on,
/// following the layout in [`write_repo`].
pub fn spec_positions(model: &GenRepo) -> Vec<(&GenSpec, usize)> {
    let mut next_line: Vec<usize> = (0..SEGMENTS.len())
        .map(|seg| specs_header(seg).lines().count() + 1)
        .collect();
    model
        .specs
        .iter()
        .map(|s| {
            let line = next_line[s.segment];
            next_line[s.segment] += 1;
            (s, line)
        })
        .collect()
}

// ── Metamorphic helpers ───────────────────────────────────────────────

/// Findings in the order the checks produced them, paths made
/// repo-relative. Use when order itself is under test.
pub fn ordered(repo: &LidRepo, findings: &[Finding]) -> Vec<NormFinding> {
    findings.iter().map(|f| normalize_one(repo, f)).collect()
}

/// Every file under `dir`, recursively; empty when `dir` is absent.
pub fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(files_under(&path));
        } else {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// Rewrite every file under `root` that `pick` selects.
pub fn rewrite_files(root: &Path, pick: impl Fn(&Path) -> bool, f: impl Fn(&str) -> String) {
    for path in files_under(root).into_iter().filter(|p| pick(p)) {
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, f(&text)).unwrap();
    }
}

/// Two copies of the same generated repo: a baseline and a variant for
/// a metamorphic property to change.
pub fn twin_repos(model: &GenRepo) -> (TempDir, TempDir) {
    let baseline = tempfile::tempdir().unwrap();
    let variant = tempfile::tempdir().unwrap();
    write_repo(baseline.path(), model);
    write_repo(variant.path(), model);
    (baseline, variant)
}

/// Load both repos and require identical findings, reporting only the
/// findings that differ. A variant that fails to load is a failure.
pub fn assert_same_findings(baseline: &Path, variant: &Path) -> Result<(), TestCaseError> {
    let base = LidRepo::discover(baseline).unwrap();
    let var = LidRepo::discover(variant);
    prop_assert!(var.is_ok(), "variant failed to load: {:?}", var.err());
    let var = var.unwrap();
    let expected = normalize(&base, &run_all(&base));
    let actual = normalize(&var, &run_all(&var));
    let only_variant: Vec<_> = actual.difference(&expected).collect();
    let only_baseline: Vec<_> = expected.difference(&actual).collect();
    prop_assert!(
        only_variant.is_empty() && only_baseline.is_empty(),
        "only in variant: {only_variant:#?}\nonly in baseline: {only_baseline:#?}"
    );
    Ok(())
}
