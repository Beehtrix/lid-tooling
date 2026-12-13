//! Stateful, model-based test of lid-mcp: random sequences of write tools,
//! edits made behind the server's back, and queries against one live server.
//!
//! The oracle for every query is the project on disk now, loaded by
//! lid-core, so the invariants hold for any sequence:
//! - the server's view is fresh, whoever changed the files (MCP-054);
//! - a failed write changes no file (MCP-011);
//! - writes and lookups respect segment ownership (MCP-040, MCP-041, MCP-050,
//!   MCP-051).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

use std::fs;
use std::path::Path;

use lid_conformance::generate::{
    Decisions, Declared, Form, GenProject, GenSeg, GenSpec, POOL, Status, write_project,
};
use lid_conformance::norm::{diff, without_lines};
use lid_conformance::surfaces::{self, mcp::Mcp};
use proptest::prelude::*;
use serde_json::json;

/// Segments in the starting project (pool indices: task, task-tracker,
/// prior-src, prior-srch), plus a name that is not a segment.
const SEGS: [&str; 5] = ["task", "task-tracker", "prior-src", "prior-srch", "tsak"];
const PREFIXES: [&str; 5] = ["TASK", "TASK-TRACKER", "PRIOR-SRC", "PRIOR-SRCH", "TSAK"];

#[derive(Debug, Clone)]
enum Op {
    AddSpec {
        seg: usize,
        prefix: usize,
        number: u16,
    },
    SetStatus {
        prefix: usize,
        number: u16,
        status: &'static str,
    },
    SetText {
        prefix: usize,
        number: u16,
    },
    /// An agent's own edit tool adds a citation file.
    ExternalCite {
        prefix: usize,
        number: u16,
        test: bool,
        n: u8,
    },
    /// An agent's own edit tool deletes a spec line.
    ExternalDelete {
        prefix: usize,
        number: u16,
    },
    Check,
    ListSpecs {
        seg: usize,
    },
    GetSegment {
        seg: usize,
    },
}

fn arb_op() -> impl Strategy<Value = Op> {
    let id = (0..5usize, 1u16..5);
    prop_oneof![
        3 => (0..5usize, id.clone()).prop_map(|(seg, (prefix, number))| Op::AddSpec { seg, prefix, number }),
        2 => (id.clone(), prop::sample::select(vec!["open", "implemented", "deferred", "bogus"]))
            .prop_map(|((prefix, number), status)| Op::SetStatus { prefix, number, status }),
        1 => id.clone().prop_map(|(prefix, number)| Op::SetText { prefix, number }),
        2 => (id.clone(), any::<bool>(), 0u8..4)
            .prop_map(|((prefix, number), test, n)| Op::ExternalCite { prefix, number, test, n }),
        1 => id.clone().prop_map(|(prefix, number)| Op::ExternalDelete { prefix, number }),
        2 => Just(Op::Check),
        1 => (0..5usize).prop_map(|seg| Op::ListSpecs { seg }),
        1 => (0..5usize).prop_map(|seg| Op::GetSegment { seg }),
    ]
}

fn spec_id(prefix: usize, number: u16) -> String {
    format!("{}-{number:03}", PREFIXES[prefix])
}

fn start(dir: &Path) {
    let seg = |pool: usize| GenSeg {
        pool,
        declared: Declared::Derived,
        decisions: Decisions::Rows,
        specs: vec![GenSpec {
            prefix_of: pool,
            number: 1,
            status: Status::Open,
            section: 0,
            form: Form::Proper,
        }],
    };
    write_project(
        dir,
        &GenProject {
            segs: vec![seg(1), seg(2), seg(3), seg(4)],
            blocks: vec![],
            citations: vec![],
        },
    );
    assert_eq!(POOL[1].id, SEGS[0]);
}

fn snapshot(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<_> = walk(root)
        .into_iter()
        .map(|p| (p.to_string_lossy().into_owned(), fs::read(&p).unwrap()))
        .collect();
    out.sort();
    out
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

/// Specs `segment` owns, from disk: the IDs in `<segment>-specs.md`.
fn owned(root: &Path, segment: &str) -> Vec<String> {
    let repo = lid_core::LidRepo::discover(root).unwrap();
    let mut ids: Vec<String> = repo
        .segment_spec_file(segment)
        .map(|f| f.specs.iter().map(|s| s.id.to_string()).collect())
        .unwrap_or_default();
    ids.sort();
    ids
}

fn listed(v: &serde_json::Value) -> Vec<String> {
    let mut ids: Vec<String> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    ids.sort();
    ids
}

/// Run `ops`; when `ownership` is set, also check the ownership invariants.
fn run(ops: &[Op], ownership: bool) -> Result<(), TestCaseError> {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    start(root);
    let mut m = Mcp::start();
    for (step, op) in ops.iter().enumerate() {
        let before = snapshot(root);
        let write = |m: &mut Mcp, tool: &str, args: serde_json::Value| {
            let r = m.call(tool, &args);
            (r.failed(), r.text)
        };
        let outcome = match op {
            Op::AddSpec {
                seg,
                prefix,
                number,
            } => Some(write(
                &mut m,
                "lid_add_spec",
                json!({
                "project_root": root, "segment_id": SEGS[*seg], "spec_id": spec_id(*prefix, *number),
                "text": "The system shall do a generated thing."}),
            )),
            Op::SetStatus {
                prefix,
                number,
                status,
            } => Some(write(
                &mut m,
                "lid_update_spec_status",
                json!({
                "project_root": root, "spec_id": spec_id(*prefix, *number), "status": status}),
            )),
            Op::SetText { prefix, number } => Some(write(
                &mut m,
                "lid_update_spec_text",
                json!({
                "project_root": root, "spec_id": spec_id(*prefix, *number), "new_text": "The system shall do a revised thing."}),
            )),
            Op::ExternalCite {
                prefix,
                number,
                test,
                n,
            } => {
                let rel = if *test {
                    format!("tests/ext{n}.rs")
                } else {
                    format!("src/ext{n}.rs")
                };
                lid_conformance::generate::write(
                    root,
                    &rel,
                    &format!("// @spec {}\n", spec_id(*prefix, *number)),
                );
                None
            }
            Op::ExternalDelete { prefix, number } => {
                let id = format!("**{}**", spec_id(*prefix, *number));
                for p in walk(&root.join("docs/intent")) {
                    let text = fs::read_to_string(&p).unwrap();
                    if text.contains(&id) {
                        let kept: String = text
                            .lines()
                            .filter(|l| !l.contains(&id))
                            .fold(String::new(), |acc, l| acc + l + "\n");
                        fs::write(&p, kept).unwrap();
                    }
                }
                None
            }
            Op::Check => {
                let core = without_lines(&surfaces::core::findings(root));
                let mcp = without_lines(&m.findings(root));
                prop_assert!(
                    core == mcp,
                    "step {step}: stale or divergent lid_check:\n{}",
                    diff("disk", &core, "lid-mcp", &mcp)
                );
                None
            }
            Op::ListSpecs { seg } => {
                let r = m.call(
                    "lid_list_specs",
                    &json!({"project_root": root, "segment_id": SEGS[*seg]}),
                );
                if ownership && !r.failed() {
                    prop_assert_eq!(
                        listed(&r.json()),
                        owned(root, SEGS[*seg]),
                        "step {}: lid_list_specs {}",
                        step,
                        SEGS[*seg]
                    );
                }
                None
            }
            Op::GetSegment { seg } => {
                let r = m.call(
                    "lid_get_segment",
                    &json!({"project_root": root, "segment_id": SEGS[*seg]}),
                );
                if ownership && !r.failed() {
                    prop_assert_eq!(
                        listed(&r.json()["specs"]),
                        owned(root, SEGS[*seg]),
                        "step {}: lid_get_segment {}",
                        step,
                        SEGS[*seg]
                    );
                }
                None
            }
        };
        if let Some((failed, text)) = outcome {
            if failed {
                prop_assert!(
                    before == snapshot(root),
                    "step {step}: failed write {op:?} changed files: {text}"
                );
            } else if ownership
                && let Op::AddSpec {
                    seg,
                    prefix,
                    number,
                } = op
            {
                prop_assert!(
                    *seg < 4,
                    "step {step}: add_spec accepted unknown segment {}: {text}",
                    SEGS[*seg]
                );
                prop_assert!(
                    owned(root, SEGS[*seg]).contains(&spec_id(*prefix, *number)) && prefix == seg,
                    "step {step}: add_spec put {} in segment {}: {text}",
                    spec_id(*prefix, *number),
                    SEGS[*seg]
                );
            }
        }
    }
    Ok(())
}

fn cases() -> u32 {
    std::env::var("LID_SURFACE_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(24)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    // @spec MCP-011, MCP-054
    #[test]
    fn mcp_view_is_fresh_and_failed_writes_change_nothing(ops in prop::collection::vec(arb_op(), 1..14)) {
        run(&ops, false)?;
    }

    // @spec MCP-040, MCP-041, MCP-050, MCP-051
    #[test]
    fn mcp_writes_and_lookups_respect_ownership(ops in prop::collection::vec(arb_op(), 1..14)) {
        run(&ops, true)?;
    }
}
