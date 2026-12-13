//! Field test on real LID projects: `LID_CORPUS=<dir> cargo test -p
//! lid-conformance --test corpus -- --ignored --nocapture`.
//!
//! Every directory under `LID_CORPUS` that holds a `docs/arrows/index.yaml`
//! is a project. Hard failures (the test fails): a project lidc cannot load,
//! surfaces that disagree, or query commands that disagree with their MCP
//! twins. A project lidc refuses for a `schema_version` older than 2 is
//! skipped, as is one named in `LID_CORPUS/.lid-corpus-skip` (one `name  reason` per line,
//! `#` comments): a known-malformed index. A `` `code span` `` in the reason
//! pins the error the entry is for; a listed project refused for anything
//! else fails, and so does an entry no refused project used or a name
//! listed twice. Any other load
//! error is a regression, and so is a run where every project was skipped. Differences between the reference model and lid-core are listed for
//! triage, since real projects use inputs the model does not cover
//! (`.gitignore`, arrow-doc `### Tests` / `### Code` declarations).
//! The report goes to `target/corpus-report.md`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::similar_names,
    clippy::many_single_char_names
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use lid_conformance::model::{MODEL_CHECKS, Model};
use lid_conformance::norm::{bag, diff, only, rel, without_lines};
use lid_conformance::surfaces::{self, cli, mcp::Mcp};
use serde_json::{Value, json};

/// Project roots under `dir`: the directories holding `docs/arrows/index.yaml`,
/// shallowest first, skipping projects nested in one already found.
fn projects(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if d.join("docs/arrows/index.yaml").is_file() {
            found.push(d);
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if p.is_dir() && !name.starts_with('.') && name != "node_modules" && name != "target" {
                stack.push(p);
            }
        }
    }
    found.sort();
    found
}

/// One `.lid-corpus-skip` entry: why the project is listed, and the text
/// its load error must contain (the reason's first `` `code span` ``), if
/// the entry pins one.
#[derive(Debug, PartialEq, Eq)]
struct Skip {
    reason: String,
    expect: Option<String>,
}

/// A project name as the skip file and the report spell it: `/`-separated,
/// with no trailing `/`.
fn skip_key(name: &str) -> String {
    name.replace('\\', "/").trim_end_matches('/').to_owned()
}

/// The entries of a `.lid-corpus-skip` file (`name  reason` per line, `#`
/// comments and blank lines ignored), and the names listed more than once.
/// The last line for a name wins, so an earlier one would be dropped
/// unseen: a duplicate is reported rather than collapsed.
fn parse_skips(text: &str) -> (BTreeMap<String, Skip>, Vec<String>) {
    let mut skips = BTreeMap::new();
    let mut duplicates = Vec::new();
    for l in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let (n, r) = l.split_once(char::is_whitespace).unwrap_or((l, "listed"));
        let reason = r.trim().to_owned();
        let expect = reason
            .split('`')
            .nth(1)
            .filter(|s| !s.is_empty() && reason.matches('`').count() >= 2)
            .map(str::to_owned);
        let key = skip_key(n);
        if skips.insert(key.clone(), Skip { reason, expect }).is_some() {
            duplicates.push(key);
        }
    }
    (skips, duplicates)
}

/// The text of the skip file at `path`: empty when there is none, an error
/// when it exists but cannot be read.
fn read_skips(path: &Path) -> std::io::Result<String> {
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        r => r,
    }
}

/// What to do with a project lidc refused with `msg`.
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    /// Skip it, for this reason.
    Skip(String),
    /// Listed, but refused for something other than what the entry pins:
    /// a new load error, which the entry must not hide.
    Mismatch { expected: String },
    /// Not listed and not an older schema: a regression.
    Fail,
}

fn classify_refusal(name: &str, msg: &str, skips: &BTreeMap<String, Skip>) -> Refusal {
    if let Some(skip) = skips.get(&skip_key(name)) {
        return match &skip.expect {
            Some(expected) if !msg.contains(expected.as_str()) => Refusal::Mismatch {
                expected: expected.clone(),
            },
            _ => Refusal::Skip(skip.reason.clone()),
        };
    }
    let older = regex::Regex::new(r"schema_version (\d+) is not supported")
        .expect("valid regex")
        .captures(msg)
        .and_then(|c| c[1].parse::<u32>().ok())
        .is_some_and(|found| found < OLDEST_LOADABLE_SCHEMA);
    if older {
        return Refusal::Skip("unsupported schema_version".to_owned());
    }
    Refusal::Fail
}

/// The skip entries no refused project used: a typo, or a project that
/// loads now and should come off the list.
fn stale_skips<'a>(skips: &'a BTreeMap<String, Skip>, used: &BTreeSet<String>) -> Vec<&'a str> {
    skips
        .keys()
        .filter(|k| !used.contains(*k))
        .map(String::as_str)
        .collect()
}

/// The run's use of the skip file: which entries a refused project used.
struct SkipLedger<'a> {
    skips: &'a BTreeMap<String, Skip>,
    used: BTreeSet<String>,
}

impl<'a> SkipLedger<'a> {
    fn new(skips: &'a BTreeMap<String, Skip>) -> Self {
        Self {
            skips,
            used: BTreeSet::new(),
        }
    }

    /// Classify a refusal of project `name`, recording the entry it used.
    fn refused(&mut self, name: &str, msg: &str) -> Refusal {
        let key = skip_key(name);
        if self.skips.contains_key(&key) {
            self.used.insert(key);
        }
        classify_refusal(name, msg, self.skips)
    }

    /// The hard failures for the entries no refused project used.
    fn stale(&self) -> Vec<String> {
        stale_skips(self.skips, &self.used)
            .into_iter()
            .map(|s| {
                format!("{s}: stale .lid-corpus-skip entry: no project by that name was refused")
            })
            .collect()
    }
}

fn lidc_json(root: &Path, args: &[&str]) -> (Option<i32>, Value) {
    let mut all = vec!["--root", root.to_str().unwrap(), "--json"];
    all.extend(args);
    let out = cli::run(&all);
    let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.code(), v)
}

fn relative(root: &Path, mut v: Value) -> Value {
    match &mut v {
        Value::Array(items) => items.iter_mut().for_each(|i| *i = relative(root, i.take())),
        Value::Object(map) => {
            for (k, val) in map.iter_mut() {
                if (k == "file" || k == "path") && val.is_string() {
                    *val = json!(rel(root, val.as_str().unwrap()));
                } else {
                    *val = relative(root, val.take());
                }
            }
        }
        _ => {}
    }
    v
}

/// The oldest `schema_version` lidc must load. Only a refusal of an older one
/// is skipped: a refusal of this one or newer is lidc losing support.
const OLDEST_LOADABLE_SCHEMA: u32 = 2;

#[test]
#[ignore = "field test: set LID_CORPUS to a directory of real LID projects"]
fn real_projects_load_and_every_surface_agrees() {
    let Ok(dir) = std::env::var("LID_CORPUS") else {
        panic!("set LID_CORPUS")
    };
    let roots = projects(Path::new(&dir));
    assert!(!roots.is_empty(), "no LID projects under {dir}");
    let mut report = String::from(
        "# Corpus report\n\n| Project | Load | Segments | Specs | Citations | Findings (e/w/i) | Surfaces | Queries | Model diffs | Time |\n|---|---|---|---|---|---|---|---|---|---|\n",
    );
    let mut hard = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let skip_path = Path::new(&dir).join(".lid-corpus-skip");
    let (known_skips, duplicates) = parse_skips(
        &read_skips(&skip_path).unwrap_or_else(|e| panic!("{}: {e}", skip_path.display())),
    );
    for d in duplicates {
        hard.push(format!("{d}: duplicate .lid-corpus-skip entry"));
    }
    let mut ledger = SkipLedger::new(&known_skips);
    let mut model_notes = String::new();
    let mut checked = 0usize;

    for root in &roots {
        let name = skip_key(
            &root
                .strip_prefix(&dir)
                .unwrap_or(root)
                .display()
                .to_string(),
        );
        let t = Instant::now();
        let fail = |what: String, hard: &mut Vec<String>| hard.push(format!("{name}: {what}"));

        let (code, check) = lidc_json(root, &["check"]);
        let refusal = check["error"]["message"]
            .as_str()
            .filter(|_| code == Some(2));
        if let Some(msg) = refusal {
            match ledger.refused(&name, msg) {
                Refusal::Skip(reason) => {
                    skipped.push(format!("{name}: {reason}: {msg}"));
                    writeln!(report, "| {name} | skipped | | | | | | | | |").unwrap();
                    continue;
                }
                Refusal::Mismatch { expected } => {
                    fail(
                        format!(
                            "listed in .lid-corpus-skip for `{expected}`, but refused with: {msg}"
                        ),
                        &mut hard,
                    );
                    writeln!(report, "| {name} | **FAILED** | | | | | | | | |").unwrap();
                    continue;
                }
                Refusal::Fail => {}
            }
        }
        if code == Some(2) || check.is_null() {
            let (_, err) = lidc_json(root, &["status"]);
            fail(format!("lidc cannot load it: {err}"), &mut hard);
            writeln!(report, "| {name} | **FAILED** | | | | | | | | |").unwrap();
            continue;
        }
        checked += 1;
        let repo = lid_core::LidRepo::discover(root).unwrap();
        let by = |s: &str| check["summary"]["by_severity"][s].as_u64().unwrap_or(0);

        // Surfaces.
        let core = surfaces::core::findings(root);
        let cli_b = surfaces::cli::findings(root);
        let mut surface_ok = true;
        if core != cli_b {
            surface_ok = false;
            fail(
                format!("lid-core vs lidc:\n{}", diff("core", &core, "lidc", &cli_b)),
                &mut hard,
            );
        }
        let mut m = Mcp::start();
        let mcp_b = m.findings(root);
        if core != mcp_b {
            surface_ok = false;
            fail(
                format!(
                    "lid-core vs lid-mcp:\n{}",
                    diff("core", &core, "mcp", &mcp_b)
                ),
                &mut hard,
            );
        }
        let located = bag(core
            .iter()
            .filter(|((_, _, p, _), _)| p.is_some())
            .flat_map(|(k, n)| std::iter::repeat_n(k.clone(), *n)));
        let lsp_b = surfaces::lsp::findings(root).diagnostics;
        if without_lines(&located) != without_lines(&lsp_b) {
            surface_ok = false;
            fail(
                format!(
                    "lid-core vs lid-lsp:\n{}",
                    diff(
                        "core",
                        &without_lines(&located),
                        "lsp",
                        &without_lines(&lsp_b)
                    )
                ),
                &mut hard,
            );
        }

        // Query commands vs their MCP twins.
        let mut queries_ok = true;
        let mut q = |what: String, ok: bool, hard: &mut Vec<String>| {
            if !ok {
                queries_ok = false;
                hard.push(format!("{name}: {what}"));
            }
        };
        let (_, all_specs) = lidc_json(root, &["specs"]);
        let mcp_specs = m.call("lid_list_specs", &json!({"project_root": root}));
        q(
            "lidc specs vs lid_list_specs".into(),
            relative(root, mcp_specs.json()) == all_specs,
            &mut hard,
        );
        for seg in repo.index.arrows.keys().map(ToString::to_string) {
            let (c, cli_v) = lidc_json(root, &["next-id", &seg]);
            let r = m.call(
                "lid_next_spec_id",
                &json!({"project_root": root, "segment_id": seg}),
            );
            q(
                format!("next-id {seg}"),
                (c == Some(0)) != r.failed() && (r.failed() || relative(root, r.json()) == cli_v),
                &mut hard,
            );
        }
        let mut ids: Vec<String> = repo.citations.iter().map(|c| c.id.to_string()).collect();
        ids.sort();
        ids.dedup();
        for id in ids.iter().take(200) {
            let (_, cli_v) = lidc_json(root, &["refs", id]);
            let r = m.call(
                "lid_find_spec_references",
                &json!({"project_root": root, "spec_id": id}),
            );
            let cli_entries: Vec<Value> = cli_v
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|e| json!({"file": e["file"], "line": e["line"], "kind": e["kind"]}))
                        .collect()
                })
                .unwrap_or_default();
            q(
                format!("refs {id}"),
                relative(root, r.json()) == Value::Array(cli_entries),
                &mut hard,
            );
        }
        let files: Vec<String> = Model::all_files(root).into_iter().take(400).collect();
        let mut args = vec!["impact", "--transitive"];
        args.extend(files.iter().map(String::as_str));
        let (_, cli_imp) = lidc_json(root, &args);
        let r = m.call(
            "lid_impact",
            &json!({"project_root": root, "files": files, "transitive": true}),
        );
        q(
            "lidc impact vs lid_impact".into(),
            r.json() == cli_imp,
            &mut hard,
        );

        // Reference model, for triage.
        let model = Model::load(root);
        let expected = bag(model.findings());
        let actual = only(&core, &MODEL_CHECKS);
        let model_diff = diff("model", &expected, "lid-core", &actual);
        let n_model = model_diff.lines().count();
        if n_model > 0 {
            let shown = model_diff
                .lines()
                .take(25)
                .fold(String::new(), |mut acc, l| {
                    writeln!(acc, "{l}").unwrap();
                    acc
                });
            writeln!(
                model_notes,
                "\n### {name} ({n_model} lines)\n\n```text\n{shown}```"
            )
            .unwrap();
        }
        let specs_n = repo.specs.iter().map(|f| f.specs.len()).sum::<usize>();
        writeln!(
            report,
            "| {name} | ok | {} | {specs_n} | {} | {}/{}/{} | {} | {} | {n_model} | {:.1}s |",
            repo.index.arrows.len(),
            repo.citations.len(),
            by("error"),
            by("warning"),
            by("info"),
            if surface_ok { "agree" } else { "**differ**" },
            if queries_ok { "agree" } else { "**differ**" },
            t.elapsed().as_secs_f64()
        )
        .unwrap();
    }
    hard.extend(ledger.stale());
    report.push_str("\n## Skipped\n\n");
    if skipped.is_empty() {
        report.push_str("None.\n");
    }
    for sk in &skipped {
        writeln!(report, "- {sk}").unwrap();
    }
    report.push_str("\n## Hard failures\n\n");
    if hard.is_empty() {
        report.push_str("None.\n");
    }
    for h in &hard {
        writeln!(report, "- {}", h.replace('\n', "\n  ")).unwrap();
    }
    report.push_str("\n## Model vs lid-core differences (triage)\n");
    report.push_str(if model_notes.is_empty() {
        "\nNone.\n"
    } else {
        &model_notes
    });
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/corpus-report.md");
    std::fs::write(&out, &report).unwrap();
    eprintln!("{report}");
    assert!(
        checked > 0 || !hard.is_empty(),
        "every project was skipped; see {}",
        out.display()
    );
    assert!(
        hard.is_empty(),
        "{} hard failures; see {}",
        hard.len(),
        out.display()
    );
}

const SKIP_FILE: &str = "# known-malformed indexes\n\
    team/a/   segments are a list (`arrows` as a map)\n\
    b  hand-edited, no detail\n\
    \n";

#[test]
fn skip_entries_are_keyed_by_slash_path_and_may_pin_the_error() {
    let (skips, duplicates) = parse_skips(SKIP_FILE);
    assert_eq!(duplicates.len(), 0, "{duplicates:?}");
    assert_eq!(skips.keys().collect::<Vec<_>>(), ["b", "team/a"]);
    assert_eq!(skips["team/a"].expect.as_deref(), Some("arrows"));
    assert_eq!(skips["b"].expect, None);
    assert_eq!(skip_key(r"team\a"), "team/a");
    let pin = |text: &str, key: &str| parse_skips(text).0[key].expect.clone();
    // An unbalanced or empty code span pins nothing.
    assert_eq!(pin("a  broken `arrows\n", "a"), None);
    assert_eq!(pin("a  x `` y\n", "a"), None);
    assert_eq!(pin("a\tr `p`\n", "a").as_deref(), Some("p"));
    assert!(parse_skips(r"t\a  r").0.contains_key("t/a"));
}

#[test]
fn duplicate_skip_entries_are_reported() {
    let (skips, duplicates) = parse_skips("team/a  pinned (`arrows`)\nteam/a/  no pin\n");
    assert_eq!(skips.len(), 1);
    assert_eq!(duplicates, ["team/a"]);
}

#[test]
fn an_unreadable_skip_file_is_an_error_and_a_missing_one_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(read_skips(&dir.path().join("none")).unwrap(), "");
    assert!(read_skips(dir.path()).is_err());
}

#[test]
fn a_run_reports_mismatched_and_stale_entries() {
    let (skips, _) = parse_skips(SKIP_FILE);
    let mut ledger = SkipLedger::new(&skips);
    assert_eq!(
        ledger.refused("team/a", "index.yaml: unknown field `parent`"),
        Refusal::Mismatch {
            expected: "arrows".to_owned()
        }
    );
    assert_eq!(ledger.refused("c", "bad yaml"), Refusal::Fail);
    assert_eq!(
        ledger.stale(),
        ["b: stale .lid-corpus-skip entry: no project by that name was refused"]
    );
}

#[test]
fn a_listed_refusal_is_skipped_only_for_the_error_it_pins() {
    let (skips, _) = parse_skips(SKIP_FILE);
    assert_eq!(
        classify_refusal("team/a", "index.yaml: `arrows` must be a map", &skips),
        Refusal::Skip("segments are a list (`arrows` as a map)".to_owned())
    );
    assert_eq!(
        classify_refusal("team/a", "index.yaml: unknown field `parent`", &skips),
        Refusal::Mismatch {
            expected: "arrows".to_owned()
        }
    );
    // An entry without a pin skips any refusal.
    assert!(matches!(
        classify_refusal("b", "anything", &skips),
        Refusal::Skip(_)
    ));
    assert!(matches!(
        classify_refusal("c", "schema_version 1 is not supported", &skips),
        Refusal::Skip(_)
    ));
    assert_eq!(classify_refusal("c", "bad yaml", &skips), Refusal::Fail);
}

#[test]
fn skip_entries_no_refused_project_used_are_stale() {
    let (skips, _) = parse_skips(SKIP_FILE);
    let used = BTreeSet::from(["team/a".to_owned()]);
    assert_eq!(stale_skips(&skips, &used), ["b"]);
}

fn unsupported(found: u32, supported: &'static [u32]) -> String {
    lid_core::LidError::UnsupportedSchemaVersion { found, supported }.to_string()
}

#[test]
fn refusal_of_an_older_schema_version_is_skipped() {
    let msg = unsupported(1, &[2]);
    assert_eq!(
        classify_refusal("p", &msg, &BTreeMap::new()),
        Refusal::Skip("unsupported schema_version".to_owned())
    );
}

#[test]
fn refusal_of_a_version_lidc_should_read_is_a_hard_failure() {
    let msg = unsupported(2, &[3]);
    assert_eq!(classify_refusal("p", &msg, &BTreeMap::new()), Refusal::Fail);
}

#[test]
fn other_refusals_fail_unless_the_project_is_listed() {
    let (skips, _) = parse_skips("p3 broken yaml\n");
    assert_eq!(classify_refusal("p1", "bad yaml", &skips), Refusal::Fail);
    assert_eq!(
        classify_refusal("p3", "bad yaml", &skips),
        Refusal::Skip("broken yaml".to_owned())
    );
}

#[test]
fn skip_file_has_comments_blank_lines_and_a_default_reason() {
    let (skips, _) = parse_skips("# c\n\np3 broken yaml\nq\n");
    assert_eq!(skips.keys().collect::<Vec<_>>(), ["p3", "q"]);
    assert_eq!(skips["p3"].reason, "broken yaml");
    assert_eq!(skips["q"].reason, "listed");
}
