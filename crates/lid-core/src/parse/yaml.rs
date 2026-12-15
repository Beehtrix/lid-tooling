//! Parse `docs/arrows/index.yaml` into an [`ArrowIndex`].
//!
//! The schema is fixed by `model::arrow`; this module only adds the
//! `fs::read_to_string` boilerplate and a single conversion point from
//! `serde_yaml_ng` errors into [`LidError`].

use std::fs;
use std::path::Path;

use crate::error::{LidError, Result};
use serde_yaml_ng::Value;

use crate::model::{ArrowIndex, IndexProblem, SegmentId, Status};

/// Load an [`ArrowIndex`] from a YAML file on disk.
///
/// # Errors
/// Returns [`LidError::Io`] when the file cannot be read, or
/// [`LidError::Yaml`] when the contents do not match the schema.
pub fn load_from_path(path: &Path) -> Result<ArrowIndex> {
    let content = fs::read_to_string(path).map_err(|source| LidError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    load_from_str(&content, path)
}

/// Parse an [`ArrowIndex`] from an in-memory YAML string. The `source_path`
/// is only used to make error messages locatable; it doesn't need to exist
/// on disk.
///
/// # Errors
/// Returns [`LidError::Yaml`] when the contents do not match the schema.
pub fn load_from_str(content: &str, source_path: &Path) -> Result<ArrowIndex> {
    let content = super::strip_bom(content);
    let located = |source| LidError::Yaml {
        path: source_path.to_path_buf(),
        source: Box::new(source),
        hint: None,
    };
    let mut value: Value = serde_yaml_ng::from_str(content).map_err(located)?;
    let problems = repair(&mut value);
    // The data comes from the text: a parsed `Value` would turn an unquoted
    // `audited_sha: 8527123` into a number, and lose the error's line.
    let mut index: ArrowIndex =
        serde_yaml_ng::from_str(content).map_err(|source| LidError::Yaml {
            path: source_path.to_path_buf(),
            hint: shape_hint(&value),
            source: Box::new(source),
        })?;
    index.problems = problems;
    index
        .problems
        .extend(crate::settings::resolve(&index.settings).1);
    for p in &mut index.problems {
        p.line = key_line(content, &p.key);
    }
    Ok(index)
}

/// The 1-based line of the dotted `key` (`arrows.auth.status`) in a block
/// mapping, or of its deepest component written there; `None` when even
/// the first is missing. Each component is looked for among the lines
/// indented deeper than its parent, up to the next line that is not.
fn key_line(content: &str, key: &str) -> Option<usize> {
    let lines: Vec<&str> = content.lines().collect();
    let indent = |l: &str| l.len() - l.trim_start().len();
    let is_key = |l: &str, name: &str| {
        let t = l.trim_start();
        [
            format!("{name}:"),
            format!("\"{name}\":"),
            format!("'{name}':"),
        ]
        .iter()
        .any(|k| t.starts_with(k.as_str()))
    };
    let mut found: Option<usize> = None;
    let mut parent_indent: Option<usize> = None;
    for name in key.split('.') {
        let start = found.map_or(0, |i| i + 1);
        let mut hit = None;
        for (i, l) in lines.iter().enumerate().skip(start) {
            let t = l.trim_start();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            if parent_indent.is_some_and(|p| indent(l) <= p) {
                break;
            }
            if is_key(l, name) {
                hit = Some(i);
                break;
            }
        }
        let Some(i) = hit else { break };
        found = Some(i);
        parent_indent = Some(indent(lines[i]));
    }
    found.map(|i| i + 1)
}

/// What LID expects, for a file that is YAML but not in LID's index format;
/// every hint that applies, so one round of fixes is enough.
fn shape_hint(value: &Value) -> Option<String> {
    let root = value.as_mapping();
    let get = |key: &str| root.and_then(|m| m.get(key));
    let mut hints = Vec::new();
    if get("schema_version").is_none_or(Value::is_null) {
        hints.push(
            "LID's index.yaml starts with `schema_version: 2` (or 1 for the flat docs/specs/ and \
             docs/llds/ layout)"
                .to_owned(),
        );
        if get("segments").is_some() && get("arrows").is_none() {
            hints.push("LID lists segments under `arrows:`, not `segments:`".to_owned());
        }
    }
    let arrows = get("arrows").or_else(|| get("segments"));
    if arrows.is_some_and(Value::is_sequence) {
        hints.push(
            "`arrows` must be a map keyed by segment ID (`arrows:`, then `  auth:` with its \
             `status:` and `detail:`), not a list of `- id:` entries"
                .to_owned(),
        );
    }
    let segments = arrows.and_then(Value::as_mapping);
    if let Some(id) = segments.and_then(|m| m.iter().find_map(|(k, v)| invalid_segment_id(k, v))) {
        hints.push(format!(
            "segment IDs are lower-case kebab-case (a letter, then letters, digits and `-`), \
             as `arrows` keys and in `parent`, `children`, `blocks`, `blockedBy` and \
             `merged_into`; `{id}` is not one"
        ));
    }
    if segments.is_some_and(|m| {
        m.values()
            .any(|v| v.is_mapping() && v.get("detail").is_none())
    }) {
        hints.push(
            "every segment needs `detail:`, the path of its arrow doc relative to docs/arrows/"
                .to_owned(),
        );
    }
    (!hints.is_empty()).then(|| hints.join("; "))
}

/// The first string that is not a valid segment ID among a segment's key and
/// the IDs it names.
fn invalid_segment_id(key: &Value, segment: &Value) -> Option<String> {
    let named = ["parent", "children", "blocks", "blockedBy", "merged_into"]
        .into_iter()
        .filter_map(|field| segment.get(field))
        .flat_map(|v| match v {
            Value::Sequence(items) => items.iter().collect(),
            other => vec![other],
        });
    std::iter::once(key)
        .chain(named)
        .filter_map(Value::as_str)
        .find(|id| SegmentId::parse(id).is_err())
        .map(str::to_owned)
}

/// Find what the lenient fields of [`ArrowIndex`] repair, so each repair is
/// reported. The rules here and there must agree:
///
/// - `taxonomy.<cluster>: standalone` is a single-segment cluster (upstream
///   LID's index schema) and becomes `[<cluster>]`;
/// - any other taxonomy value that is not a list of names is dropped;
/// - a segment's unknown or missing `status` is read as `UNMAPPED`;
/// - an unknown or wrong-shaped `settings` entry is dropped (the rules are
///   [`crate::model::arrow::settings_from_value`], shared with the data);
/// - a non-null root `segments:` with no or a null `arrows:` (another tool's
///   layout) is ignored, so the project loads with no segments.
///
/// Taxonomy is organisational only, and one bad status should not hide every
/// other segment's findings.
fn repair(value: &mut Value) -> Vec<IndexProblem> {
    let mut problems = Vec::new();
    let Some(root) = value.as_mapping_mut() else {
        return problems;
    };
    if root.get("segments").is_some_and(|v| !v.is_null())
        && root.get("arrows").is_none_or(Value::is_null)
    {
        problems.push(IndexProblem {
            key: "segments".to_owned(),
            message: "LID lists segments under `arrows:`, not `segments:`; the `segments:` \
                      entries were ignored"
                .to_owned(),
            line: None,
        });
    }
    if let Some(Value::Mapping(taxonomy)) = root.get_mut("taxonomy") {
        let mut drop = Vec::new();
        for (cluster, members) in taxonomy.iter_mut() {
            let name = cluster.as_str().unwrap_or_default().to_owned();
            match members {
                Value::String(s) if s == "standalone" && SegmentId::parse(&name).is_ok() => {
                    *members = Value::Sequence(vec![Value::String(name)]);
                }
                Value::Sequence(items)
                    if items
                        .iter()
                        .all(|i| i.as_str().is_some_and(|s| SegmentId::parse(s).is_ok())) => {}
                Value::Null => *members = Value::Sequence(Vec::new()),
                _ => {
                    problems.push(IndexProblem {
                        key: format!("taxonomy.{name}"),
                        message: format!(
                            "taxonomy cluster `{name}` must be a list of segment IDs or `standalone`; it was ignored"
                        ),
                        line: None,
                    });
                    drop.push(cluster.clone());
                }
            }
        }
        for k in drop {
            taxonomy.remove(&k);
        }
    }
    if let Some(Value::Mapping(arrows)) = root.get_mut("arrows") {
        for (seg, entry) in arrows.iter_mut() {
            let name = seg.as_str().unwrap_or_default().to_owned();
            let Value::Mapping(fields) = entry else {
                continue;
            };
            let status = fields.get("status").cloned();
            let message = match &status {
                None | Some(Value::Null) => Some(format!(
                    "segment `{name}` has no `status`; it was read as UNMAPPED"
                )),
                Some(Value::String(s)) if Status::ALL.iter().any(|st| st.as_str() == s) => None,
                Some(other) => Some(format!(
                    "segment `{name}` has status `{}`, which is not one of {}; it was read as UNMAPPED",
                    serde_yaml_ng::to_string(other).unwrap_or_default().trim(),
                    Status::ALL.map(Status::as_str).join(", ")
                )),
            };
            if let Some(message) = message {
                fields.insert(Value::from("status"), Value::from("UNMAPPED"));
                problems.push(IndexProblem {
                    key: format!("arrows.{name}.status"),
                    message,
                    line: None,
                });
            }
        }
    }
    if let Some(settings) = root.get("settings") {
        problems.extend(crate::model::arrow::settings_from_value(settings).1);
    }
    problems
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::model::{SegmentId, Status};

    fn parse(content: &str) -> Result<ArrowIndex> {
        load_from_str(content, &PathBuf::from("<inline>"))
    }

    /// Minimal valid YAML — exercises the path where most fields default.
    const MINIMAL: &str = r"
schema_version: 1
arrows: {}
";

    /// Mirrors the upstream LID repository's `docs/arrows/index.yaml`
    /// shape (subset). Asserts the cross-module wiring works end to end.
    const UPSTREAM_SHAPED: &str = r"
schema_version: 1
last_updated: 2026-05-18

taxonomy:
  core:
    - linked-intent-dev
    - arrow-maintenance

arrows:
  linked-intent-dev:
    status: MAPPED
    sampled: 2026-05-05
    audited: null
    audited_sha: null
    blocks: [arrow-maintenance]
    blockedBy: []
    detail: linked-intent-dev.md
    next: null
    drift: null

  arrow-maintenance:
    status: MAPPED
    sampled: 2026-04-25
    blocks: []
    blockedBy: [linked-intent-dev]
    detail: arrow-maintenance.md

unmapped:
  docs:
    llds: []
    specs: []
";

    fn seg(id: &str) -> SegmentId {
        SegmentId::parse(id).unwrap()
    }

    #[test]
    fn parses_minimal_yaml() {
        let idx = parse(MINIMAL).unwrap();
        assert_eq!(idx.schema_version, 1);
        assert!(idx.arrows.is_empty());
        assert!(idx.taxonomy.is_empty());
    }

    #[test]
    fn parses_upstream_shaped_yaml() {
        let idx = parse(UPSTREAM_SHAPED).unwrap();
        assert_eq!(idx.schema_version, 1);
        assert_eq!(idx.arrows.len(), 2);

        let lid_dev = idx.arrows.get(&seg("linked-intent-dev")).unwrap();
        assert_eq!(lid_dev.status, Status::Mapped);
        assert_eq!(lid_dev.blocks, vec![seg("arrow-maintenance")]);
        assert!(lid_dev.blocked_by.is_empty(), "{:?}", lid_dev.blocked_by);
        assert_eq!(lid_dev.detail.to_string_lossy(), "linked-intent-dev.md");
        assert!(lid_dev.audited.is_none());
        assert!(lid_dev.audited_sha.is_none());

        let am = idx.arrows.get(&seg("arrow-maintenance")).unwrap();
        assert_eq!(am.blocked_by, vec![seg("linked-intent-dev")]);

        assert_eq!(
            idx.taxonomy.get("core"),
            Some(&vec![seg("linked-intent-dev"), seg("arrow-maintenance")])
        );
    }

    #[test]
    fn invalid_status_loads_as_unmapped_with_a_problem() {
        let bad = r"
schema_version: 1
arrows:
  auth:
    status: BOGUS
    detail: auth.md
  billing:
    detail: billing.md
";
        let idx = parse(bad).unwrap();
        let auth = &idx.arrows[&SegmentId::parse("auth").unwrap()];
        assert_eq!(auth.status, Status::Unmapped);
        let keys: Vec<&str> = idx.problems.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["arrows.auth.status", "arrows.billing.status"]);
        assert!(
            idx.problems[0].message.contains("BOGUS"),
            "{:?}",
            idx.problems
        );
        // The bad status's own line; the segment's line when it has none.
        let lines: Vec<Option<usize>> = idx.problems.iter().map(|p| p.line).collect();
        assert_eq!(lines, [Some(5), Some(7)]);
    }

    #[test]
    fn problems_carry_the_line_of_their_key() {
        let idx = parse(
            "schema_version: 2\n# a comment\ntaxonomy:\n  bad: {x: 1}\nsettings:\n  checks: [nope]\narrows:\n  \"status\":\n    detail: s.md\n  auth:\n    detail: a.md\n    status: NOPE\n",
        )
        .unwrap();
        let got: Vec<(&str, Option<usize>)> = idx
            .problems
            .iter()
            .map(|p| (p.key.as_str(), p.line))
            .collect();
        assert_eq!(
            got,
            [
                ("taxonomy.bad", Some(4)),
                ("arrows.status.status", Some(8)),
                ("arrows.auth.status", Some(12)),
                ("settings.checks", Some(6)),
            ]
        );
    }

    #[test]
    fn every_status_loads_without_a_problem() {
        for status in Status::ALL {
            let yaml = format!(
                "schema_version: 1\narrows:\n  auth:\n    status: {}\n    detail: auth.md\n",
                status.as_str()
            );
            let idx = parse(&yaml).unwrap();
            assert!(idx.problems.is_empty(), "{status:?}: {:?}", idx.problems);
            assert_eq!(
                idx.arrows[&SegmentId::parse("auth").unwrap()].status,
                status
            );
        }
    }

    #[test]
    fn standalone_taxonomy_cluster_is_its_own_segment() {
        let idx = parse(
            "schema_version: 2\ntaxonomy:\n  core: [auth]\n  billing: standalone\n  bad: {x: 1}\n  Worse: standalone\narrows:\n  auth:\n    status: OK\n    detail: auth.md\n",
        )
        .unwrap();
        assert_eq!(
            idx.taxonomy["billing"],
            vec![SegmentId::parse("billing").unwrap()]
        );
        assert_eq!(
            idx.taxonomy["core"],
            vec![SegmentId::parse("auth").unwrap()]
        );
        assert!(!idx.taxonomy.contains_key("bad") && !idx.taxonomy.contains_key("Worse"));
        let keys: Vec<&str> = idx.problems.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["taxonomy.bad", "taxonomy.Worse"]);
    }

    #[test]
    fn a_shape_error_after_a_repaired_value_is_the_one_reported() {
        let err = parse(
            "schema_version: 2\narrows:\n  auth:\n    status: BOGUS\n    detail: auth.md\n    blocks: {x: 1}\n",
        )
        .unwrap_err();
        let text = err.to_string();
        assert!(text.contains("expected a sequence"), "{text}");
        assert!(!text.contains("BOGUS"), "{text}");
    }

    #[test]
    fn scalars_that_look_like_numbers_keep_their_text() {
        for sha in ["8527123", "1234e56", "0012345"] {
            let idx = parse(&format!(
                "schema_version: 2\narrows:\n  auth:\n    status: OK\n    detail: auth.md\n    audited_sha: {sha}\n    next: 12\n"
            ))
            .unwrap();
            let auth = &idx.arrows[&SegmentId::parse("auth").unwrap()];
            assert_eq!(auth.audited_sha.as_ref().unwrap().as_str(), sha);
            assert_eq!(auth.next.as_deref(), Some("12"));
            assert!(idx.problems.is_empty(), "{:?}", idx.problems);
        }
    }

    #[test]
    fn the_data_and_the_reported_repairs_agree() {
        let idx = parse(
            "schema_version: 2\ntaxonomy:\n  core: [auth]\n  solo: standalone\n  empty:\n  mixed: [auth, Bad]\n  odd: 3\narrows:\n  auth:\n    status: ok\n    detail: auth.md\n    audited_sha: 8527123\n  solo:\n    status: {x: 1}\n    detail: solo.md\n",
        )
        .unwrap();
        let st = |s: &str| idx.arrows[&SegmentId::parse(s).unwrap()].status;
        assert_eq!(
            (st("auth"), st("solo")),
            (Status::Unmapped, Status::Unmapped)
        );
        let clusters: Vec<&str> = idx.taxonomy.keys().map(String::as_str).collect();
        assert_eq!(clusters, ["core", "empty", "solo"]);
        let keys: Vec<&str> = idx.problems.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "taxonomy.mixed",
                "taxonomy.odd",
                "arrows.auth.status",
                "arrows.solo.status"
            ]
        );
    }

    #[test]
    fn tagged_values_are_repaired_not_refused() {
        let idx = parse(
            "schema_version: 2\ntaxonomy:\n  auth: !x standalone\narrows:\n  auth:\n    status: !x OK\n    detail: auth.md\n",
        )
        .unwrap();
        assert_eq!(idx.arrows[&seg("auth")].status, Status::Unmapped);
        assert!(idx.taxonomy.is_empty(), "{:?}", idx.taxonomy);
        let keys: Vec<&str> = idx.problems.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["taxonomy.auth", "arrows.auth.status"]);
    }

    #[test]
    fn a_null_taxonomy_is_empty() {
        for null in ["~", "null"] {
            let idx = parse(&format!(
                "schema_version: 2\ntaxonomy: {null}\narrows:\n  auth:\n    status: OK\n    detail: auth.md\n"
            ))
            .unwrap();
            assert!(idx.taxonomy.is_empty(), "{:?}", idx.taxonomy);
            assert!(idx.problems.is_empty(), "{:?}", idx.problems);
        }
    }

    #[test]
    fn a_shape_error_keeps_its_line_number() {
        let err = parse("schema_version: 2\narrows:\n  - auth\n").unwrap_err();
        assert!(err.to_string().contains("line 3"), "{err}");
    }

    #[test]
    fn invalid_segment_name_in_blocks_returns_yaml_error() {
        let bad = r"
schema_version: 1
arrows:
  auth:
    status: MAPPED
    blocks: [Capital-Letters]
    detail: auth.md
";
        let err = parse(bad).unwrap_err();
        assert!(matches!(err, LidError::Yaml { .. }), "got {err:?}");
    }

    #[test]
    fn missing_required_field_returns_yaml_error() {
        // No `schema_version`.
        let bad = r"
arrows: {}
";
        let err = parse(bad).unwrap_err();
        assert!(matches!(err, LidError::Yaml { .. }), "got {err:?}");
    }

    fn shape_error(content: &str) -> String {
        let err = parse(content).unwrap_err();
        assert!(matches!(err, LidError::Yaml { .. }), "got {err:?}");
        err.to_string()
    }

    #[test]
    fn arrows_written_as_a_list_says_lid_expects_a_map() {
        let msg = shape_error("schema_version: 2\narrows:\n  - id: auth\n    detail: auth.md\n");
        assert!(msg.contains("must be a map keyed by segment ID"), "{msg}");
        assert!(msg.contains("not a list of `- id:` entries"), "{msg}");
        assert!(msg.contains("line 3"), "{msg}");
    }

    #[test]
    fn a_missing_schema_version_says_how_lid_indexes_start() {
        let msg = shape_error("arrows: {}\n");
        assert!(msg.contains("starts with `schema_version: 2`"), "{msg}");
        assert!(!msg.contains("segments:"), "{msg}");
        // A file listing `segments:` instead of `arrows:` is told so too.
        let msg = shape_error("segments:\n  - id: auth\n");
        assert!(msg.contains("starts with `schema_version: 2`"), "{msg}");
        assert!(
            msg.contains("LID lists segments under `arrows:`, not `segments:`"),
            "{msg}"
        );
    }

    #[test]
    fn a_null_schema_version_says_how_lid_indexes_start() {
        let msg = shape_error("schema_version:\narrows: {}\n");
        assert!(msg.contains("starts with `schema_version: 2`"), "{msg}");
    }

    #[test]
    fn a_segments_key_beside_schema_version_is_reported() {
        let idx =
            parse("schema_version: 2\nsegments:\n  auth: {status: OK, detail: auth.md}\n").unwrap();
        assert!(idx.arrows.is_empty());
        assert_eq!(
            idx.problems,
            [IndexProblem {
                key: "segments".to_owned(),
                message: "LID lists segments under `arrows:`, not `segments:`; the \
                          `segments:` entries were ignored"
                    .to_owned(),
                line: Some(2),
            }]
        );
        let idx = parse("schema_version: 2\nsegments:\n  - id: auth\n").unwrap();
        let keys: Vec<&str> = idx.problems.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["segments"]);
    }

    #[test]
    fn a_segments_key_beside_a_null_arrows_is_reported() {
        // `arrows: ~` is refused by the typed parse; a bare `arrows:` loads as empty.
        let idx =
            parse("schema_version: 2\narrows:\nsegments:\n  auth: {status: OK, detail: auth.md}\n")
                .unwrap();
        let keys: Vec<&str> = idx.problems.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["segments"]);
        let idx = parse("schema_version: 2\narrows:\nsegments:\n").unwrap();
        assert_eq!(idx.problems, []);
        let idx = parse(
            "schema_version: 2\narrows:\n  auth: {status: OK, detail: auth.md}\nsegments:\n  b: {}\n",
        )
        .unwrap();
        assert_eq!(idx.problems, []);
    }

    #[test]
    fn a_segments_key_beside_arrows_or_null_is_not_reported() {
        let idx = parse("schema_version: 2\narrows: {}\nsegments: {}\n").unwrap();
        assert_eq!(idx.problems, []);
        let idx = parse("schema_version: 2\nsegments:\n").unwrap();
        assert_eq!(idx.problems, []);
    }

    #[test]
    fn the_segments_repair_does_not_quote_the_index() {
        let idx = parse("schema_version: 2\nsegments:\n  secret-value: {detail: x.md}\n").unwrap();
        assert_eq!(idx.problems.len(), 1);
        assert!(
            !idx.problems[0].message.contains("secret-value"),
            "{:?}",
            idx.problems
        );
    }

    #[test]
    fn every_hint_that_applies_is_given_at_once() {
        let msg = shape_error("segments:\n  - id: auth\n");
        assert!(msg.contains("`schema_version: 2`"), "{msg}");
        assert!(msg.contains("under `arrows:`, not `segments:`"), "{msg}");
        assert!(msg.contains("not a list of `- id:` entries"), "{msg}");
        let msg = shape_error("schema_version: 2\narrows:\n  PAID:\n    status: OK\n");
        assert!(msg.contains("`PAID` is not one"), "{msg}");
        assert!(msg.contains("every segment needs `detail:`"), "{msg}");
        assert!(msg.contains("line 3"), "{msg}");
    }

    #[test]
    fn an_invalid_segment_id_names_the_rule_and_the_id() {
        let msg = shape_error(
            "schema_version: 2\narrows:\n  auth:\n    status: OK\n    detail: auth.md\n    parent: PAID\n",
        );
        assert!(msg.contains("lower-case kebab-case"), "{msg}");
        assert!(msg.contains("`PAID`"), "{msg}");
        // serde places it at the segment it belongs to.
        assert!(msg.contains("line 4"), "{msg}");
    }

    #[test]
    fn an_invalid_segment_id_in_a_list_or_merged_into_is_named() {
        let msg = shape_error(
            "schema_version: 2\narrows:\n  auth:\n    status: OK\n    detail: auth.md\n    children: [Bad]\n",
        );
        assert!(msg.contains("`Bad` is not one"), "{msg}");
        let msg = shape_error(
            "schema_version: 2\narrows:\n  auth:\n    status: MERGED\n    detail: auth.md\n    merged_into: Bad\n",
        );
        assert!(msg.contains("`Bad` is not one"), "{msg}");
    }

    #[test]
    fn a_segment_without_detail_says_what_detail_is() {
        let msg = shape_error("schema_version: 2\narrows:\n  auth:\n    status: OK\n");
        assert!(msg.contains("every segment needs `detail:`"), "{msg}");
        assert!(msg.contains("line 4"), "{msg}");
    }

    #[test]
    fn other_shape_errors_get_no_hint() {
        let msg = shape_error(
            "schema_version: 2\narrows:\n  auth:\n    status: OK\n    detail: auth.md\n    audited: yesterday\n",
        );
        assert!(msg.contains("line 6"), "{msg}");
        assert!(
            msg.starts_with("YAML parse error in <inline>: arrows.auth.audited:"),
            "{msg}"
        );
    }

    #[test]
    fn a_yaml_syntax_error_gets_no_shape_hint() {
        let msg = shape_error("schema_version: 2\narrows: [unclosed\n");
        for hint in [
            "must be a map",
            "starts with",
            "kebab-case",
            "needs `detail:`",
        ] {
            assert!(!msg.contains(hint), "{msg}");
        }
    }

    #[test]
    fn leading_byte_order_mark_is_ignored() {
        let idx = parse("\u{feff}schema_version: 1\narrows: {}\n").unwrap();
        assert_eq!(idx.schema_version, 1);
        assert!(idx.arrows.is_empty());

        let with_bom = parse(&format!("\u{feff}{}", UPSTREAM_SHAPED.trim_start())).unwrap();
        assert_eq!(with_bom, parse(UPSTREAM_SHAPED).unwrap());
    }

    #[test]
    fn io_error_when_file_missing() {
        let path = PathBuf::from("/definitely/does/not/exist.yaml");
        let err = load_from_path(&path).unwrap_err();
        assert!(matches!(err, LidError::Io { .. }), "got {err:?}");
    }
}
