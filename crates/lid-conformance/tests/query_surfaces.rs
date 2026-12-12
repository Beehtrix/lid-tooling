//! The lidc query commands and their lid-mcp twins return the same answer
//! for the same question, on generated projects. Both give root-relative
//! paths, so their outputs are compared as they are.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use lid_conformance::generate::{POOL, arb_project, write_project};
use lid_conformance::model::Model;
use lid_conformance::surfaces::{cli, mcp::Mcp};
use proptest::prelude::*;
use serde_json::{Value, json};

fn cases() -> u32 {
    std::env::var("LID_SURFACE_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(24)
}

fn lidc(root: &Path, args: &[&str]) -> (Option<i32>, Value) {
    let mut all = vec!["--root", root.to_str().unwrap(), "--json"];
    all.extend(args);
    let out = cli::run(&all);
    let v = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "lidc {args:?} is not JSON ({e}): {}",
            String::from_utf8_lossy(&out.stdout)
        )
    });
    (out.status.code(), v)
}

fn segments_of(root: &Path) -> Vec<String> {
    Model::load(root).segments.into_iter().collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    // @spec CLI-012, XS-005
    #[test]
    fn specs_matches_lid_list_specs(project in arb_project()) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_project(root, &project);
        let mut m = Mcp::start();
        let mut questions: Vec<(Vec<String>, Value)> = vec![(vec![], json!({}))];
        for seg in segments_of(root).into_iter().chain(["tsak".to_owned()]) {
            for status in [None, Some("open"), Some("implemented"), Some("deferred")] {
                let mut args = vec!["--segment".to_owned(), seg.clone()];
                let mut input = json!({"segment_id": seg});
                if let Some(s) = status {
                    args.extend(["--status".to_owned(), s.to_owned()]);
                    input["status"] = json!(s);
                }
                questions.push((args, input));
            }
        }
        for def in POOL {
            let p = def.derived_prefix();
            questions.push((vec!["--prefix".into(), p.clone()], json!({"prefix": p})));
        }
        for (args, mut input) in questions {
            input["project_root"] = json!(root);
            let refs: Vec<&str> = std::iter::once("specs").chain(args.iter().map(String::as_str)).collect();
            let (code, cli_v) = lidc(root, &refs);
            let r = m.call("lid_list_specs", &input);
            prop_assert_eq!(code == Some(0), !r.failed(), "lidc {:?} exit {:?} vs MCP {}", args, code, r.text);
            if !r.failed() {
                prop_assert_eq!(r.json(), cli_v, "lidc {:?}", args);
            }
        }
    }

    // @spec CLI-013, XS-006
    #[test]
    fn next_id_matches_lid_next_spec_id(project in arb_project()) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_project(root, &project);
        let mut m = Mcp::start();
        for seg in segments_of(root).into_iter().chain(["tsak".to_owned()]) {
            let (code, cli_v) = lidc(root, &["next-id", &seg]);
            let r = m.call("lid_next_spec_id", &json!({"project_root": root, "segment_id": seg}));
            prop_assert_eq!(code == Some(0), !r.failed(), "{}: lidc exit {:?}, MCP {}", seg, code, r.text);
            if !r.failed() {
                prop_assert_eq!(r.json(), cli_v, "{}", seg);
            }
        }
    }

    // @spec CLI-014, XS-007
    #[test]
    fn refs_matches_lid_find_spec_references(project in arb_project()) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_project(root, &project);
        let model = Model::load(root);
        let mut ids: Vec<String> = model.citations.iter().map(|c| c.id.clone()).collect();
        ids.extend(model.spec_files.iter().flat_map(|f| f.specs.iter().map(|s| s.id.clone())));
        ids.sort();
        ids.dedup();
        let mut m = Mcp::start();
        for id in ids {
            let (code, cli_v) = lidc(root, &["refs", &id]);
            prop_assert_eq!(code, Some(0));
            let r = m.call("lid_find_spec_references", &json!({"project_root": root, "spec_id": id}));
            prop_assert!(!r.failed(), "{}", r.text);
            // lidc adds `id` and `defined` to each entry.
            let cli_entries: Vec<Value> = cli_v
                .as_array()
                .unwrap()
                .iter()
                .map(|e| json!({"file": e["file"], "line": e["line"], "kind": e["kind"]}))
                .collect();
            prop_assert_eq!(r.json(), Value::Array(cli_entries), "{}", id);
        }
    }

    // @spec CLI-016, MCP-062
    #[test]
    fn impact_matches_lid_impact(project in arb_project(), transitive in any::<bool>()) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_project(root, &project);
        let mut files = Model::all_files(root);
        files.push("no/such/file.rs".to_owned());
        let mut m = Mcp::start();
        let mut args: Vec<&str> = vec!["impact"];
        if transitive {
            args.push("--transitive");
        }
        args.extend(files.iter().map(String::as_str));
        let (code, cli_v) = lidc(root, &args);
        prop_assert_eq!(code, Some(0));
        let r = m.call("lid_impact", &json!({"project_root": root, "files": files, "transitive": transitive}));
        prop_assert!(!r.failed(), "{}", r.text);
        prop_assert_eq!(r.json(), cli_v);
    }
}
