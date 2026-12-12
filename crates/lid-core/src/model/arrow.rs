//! Typed data model for the arrow overlay (`docs/arrows/index.yaml`).
//!
//! These are pure data types — deserialization lives in `parse::yaml` and
//! checks live in `checks::*`. The model intentionally mirrors the YAML
//! schema rather than introducing derived state, so a round-trip
//! `parse -> serialize` produces equivalent YAML.

use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use super::ids::{GitSha, SegmentId};

/// Lifecycle status of an arrow segment, exactly as encoded in `index.yaml`.
///
/// The order of variants follows the methodology's normal progression
/// (`UNMAPPED → MAPPED → AUDITED → OK`) with the recoverable detours
/// (`PARTIAL`, `BROKEN`, `STALE`) and terminal states (`OBSOLETE`,
/// `MERGED`) after.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    Unmapped,
    Mapped,
    Audited,
    Ok,
    Partial,
    Broken,
    Stale,
    Obsolete,
    Merged,
}

/// Error from parsing a status string that names no [`Status`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid status: {0}")]
pub struct ParseStatusError(pub String);

impl Status {
    /// Every status, in declaration order.
    pub const ALL: [Status; 9] = [
        Self::Unmapped,
        Self::Mapped,
        Self::Audited,
        Self::Ok,
        Self::Partial,
        Self::Broken,
        Self::Stale,
        Self::Obsolete,
        Self::Merged,
    ];

    /// Return the canonical `SCREAMING_SNAKE_CASE` string matching the serde representation.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unmapped => "UNMAPPED",
            Self::Mapped => "MAPPED",
            Self::Audited => "AUDITED",
            Self::Ok => "OK",
            Self::Partial => "PARTIAL",
            Self::Broken => "BROKEN",
            Self::Stale => "STALE",
            Self::Obsolete => "OBSOLETE",
            Self::Merged => "MERGED",
        }
    }
}

impl std::str::FromStr for Status {
    type Err = ParseStatusError;

    /// Case-insensitive parse of the canonical status names. The error
    /// carries the input uppercased.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let upper = s.to_uppercase();
        Self::ALL
            .into_iter()
            .find(|st| st.as_str() == upper)
            .ok_or(ParseStatusError(upper))
    }
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One arrow segment — the value under `arrows.{segment-id}` in `index.yaml`.
///
/// All optional fields default to `None` / empty so that minimal YAML
/// entries (just `status: UNMAPPED` plus `detail: …`) deserialize cleanly.
/// Field order matches the conventional YAML layout so that round-trips
/// (`parse → serialize`) produce minimal diffs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    /// An unknown or missing status reads as `UNMAPPED`; the loader reports it
    /// (see [`ArrowIndex::problems`]).
    #[serde(default = "unmapped", deserialize_with = "lenient_status")]
    pub status: Status,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampled: Option<NaiveDate>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audited: Option<NaiveDate>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audited_sha: Option<GitSha>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<SegmentId>,

    /// Path to the segment's detail document. For leaf segments this is
    /// a path relative to `docs/arrows/` (e.g. `linked-intent-dev/core.md`).
    /// For parent segments it is typically a path relative to `docs/arrows/`
    /// that traverses the intent tree (e.g.
    /// `../intent/linked-intent-dev/linked-intent-dev-design.md`).
    pub detail: PathBuf,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<SegmentId>,

    #[serde(default, rename = "blockedBy", skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<SegmentId>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<SegmentId>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drift: Option<String>,

    /// Target segment when `status == Status::Merged`. Required only in
    /// that state; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_into: Option<SegmentId>,
}

/// Orphans — files known to exist under the intent tree or spec files but
/// not yet attached to any arrow segment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnmappedDocs {
    /// Legacy field (pre-PR #12 layout). Kept for backward compatibility.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub llds: Vec<PathBuf>,

    /// Legacy field (pre-PR #12 layout). Kept for backward compatibility.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub specs: Vec<PathBuf>,

    /// Intent-tree files (design docs, spec files) that exist but are not
    /// yet referenced from any arrow segment. Used in the PR #12 layout
    /// where both LLDs and specs live under `docs/intent/`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub intent: Vec<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unmapped {
    #[serde(default)]
    pub docs: UnmappedDocs,
}

/// Top-level `docs/arrows/index.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArrowIndex {
    pub schema_version: u32,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_updated: Option<NaiveDate>,

    /// Free-form grouping of segments under named clusters (e.g. `core`,
    /// `experimental`). `BTreeMap` keeps cluster order stable across
    /// serialize round-trips.
    /// A `standalone` cluster is the one segment named like it; any other
    /// entry that is not a list of segment IDs is dropped and reported.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "lenient_taxonomy"
    )]
    pub taxonomy: BTreeMap<String, Vec<SegmentId>>,

    #[serde(default)]
    pub arrows: BTreeMap<SegmentId, Segment>,

    #[serde(default)]
    pub unmapped: Unmapped,

    /// Project defaults for every front end: the checks to run, the
    /// `--fail-on` level and the baseline file. See [`crate::settings`].
    #[serde(
        default,
        skip_serializing_if = "Settings::is_empty",
        deserialize_with = "lenient_settings"
    )]
    pub settings: Settings,

    /// Entries the loader could not take as written and repaired so the rest
    /// of the project still loads: an unknown or missing status (read as
    /// `UNMAPPED`) or a taxonomy entry that is not a list. The `schema` check
    /// reports each as an error.
    #[serde(skip)]
    pub problems: Vec<IndexProblem>,
}

fn unmapped() -> Status {
    Status::Unmapped
}

// Deserializing from the text, not a parsed `Value`, keeps every scalar as
// written: `audited_sha: 8527123` stays a string rather than a number. The
// lenient fields still go through `Value`, which, unlike an untagged enum,
// accepts a tagged node, so they repair exactly what `parse::yaml` reports.
fn lenient_status<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Status, D::Error> {
    Ok(match serde_yaml_ng::Value::deserialize(d)? {
        serde_yaml_ng::Value::String(s) => Status::ALL
            .into_iter()
            .find(|st| st.as_str() == s)
            .unwrap_or(Status::Unmapped),
        _ => Status::Unmapped,
    })
}

fn lenient_taxonomy<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, Vec<SegmentId>>, D::Error> {
    use serde_yaml_ng::Value;
    let raw = Option::<BTreeMap<String, Value>>::deserialize(d)?.unwrap_or_default();
    Ok(raw
        .into_iter()
        .filter_map(|(name, members)| {
            let ids = match members {
                Value::Null => Some(Vec::new()),
                Value::String(s) if s == "standalone" => {
                    SegmentId::parse(&name).ok().map(|id| vec![id])
                }
                Value::Sequence(items) => items
                    .iter()
                    .map(|i| i.as_str().and_then(|s| SegmentId::parse(s).ok()))
                    .collect::<Option<Vec<_>>>(),
                _ => None,
            };
            ids.map(|ids| (name, ids))
        })
        .collect())
}

fn lenient_settings<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Settings, D::Error> {
    Ok(settings_from_value(&serde_yaml_ng::Value::deserialize(d)?).0)
}

const SETTINGS_KEYS: [&str; 7] = [
    "checks",
    "enable",
    "fail_on",
    "baseline",
    "results",
    "base",
    "ears_lint",
];
const EARS_LINT_KEYS: [&str; 1] = ["imprecise_terms"];

/// The usable part of a `settings:` block, and a problem for each entry left
/// out because it is unknown or has the wrong shape. Both the loader's data
/// and its reported repairs come from here, so they agree.
pub(crate) fn settings_from_value(value: &serde_yaml_ng::Value) -> (Settings, Vec<IndexProblem>) {
    use serde_yaml_ng::Value;
    let mut problems = Vec::new();
    let mut settings = Settings::default();
    let fields = match value {
        Value::Null => return (settings, problems),
        Value::Mapping(m) => m,
        _ => {
            problems.push(shape_problem("settings", "a mapping"));
            return (settings, problems);
        }
    };
    for (k, v) in fields {
        let name = k.as_str().unwrap_or_default();
        match name {
            "checks" => settings.checks = string_list(v, "settings.checks", &mut problems),
            "enable" => settings.enable = string_list(v, "settings.enable", &mut problems),
            "fail_on" => settings.fail_on = text(v, "settings.fail_on", &mut problems),
            "baseline" => settings.baseline = text(v, "settings.baseline", &mut problems),
            "results" => settings.results = string_list(v, "settings.results", &mut problems),
            "base" => settings.base = text(v, "settings.base", &mut problems),
            "ears_lint" => match v {
                Value::Null => {}
                Value::Mapping(m) => {
                    for (k, v) in m {
                        let name = k.as_str().unwrap_or_default();
                        if name == "imprecise_terms" {
                            settings.ears_lint.imprecise_terms =
                                string_list(v, "settings.ears_lint.imprecise_terms", &mut problems);
                        } else {
                            problems.push(unknown_setting(
                                "settings.ears_lint",
                                name,
                                &EARS_LINT_KEYS,
                            ));
                        }
                    }
                }
                _ => problems.push(shape_problem("settings.ears_lint", "a mapping")),
            },
            _ => problems.push(unknown_setting("settings", name, &SETTINGS_KEYS)),
        }
    }
    (settings, problems)
}

fn string_list(
    v: &serde_yaml_ng::Value,
    key: &str,
    problems: &mut Vec<IndexProblem>,
) -> Vec<String> {
    match v {
        serde_yaml_ng::Value::Null => Vec::new(),
        serde_yaml_ng::Value::Sequence(items) => items
            .iter()
            .map(|i| i.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .unwrap_or_else(|| {
                problems.push(shape_problem(key, "a list of strings"));
                Vec::new()
            }),
        _ => {
            problems.push(shape_problem(key, "a list of strings"));
            Vec::new()
        }
    }
}

fn text(v: &serde_yaml_ng::Value, key: &str, problems: &mut Vec<IndexProblem>) -> Option<String> {
    match v {
        serde_yaml_ng::Value::Null => None,
        serde_yaml_ng::Value::String(s) => Some(s.clone()),
        _ => {
            problems.push(shape_problem(key, "a string"));
            None
        }
    }
}

fn shape_problem(key: &str, shape: &str) -> IndexProblem {
    IndexProblem {
        key: key.to_owned(),
        message: format!("`{key}` must be {shape}; it was ignored"),
        line: None,
    }
}

fn unknown_setting(parent: &str, name: &str, known: &[&str]) -> IndexProblem {
    let near = name.replace('-', "_").to_lowercase();
    let hint = known
        .iter()
        .find(|k| **k == near)
        .map(|k| format!(" (did you mean `{k}`?)"))
        .unwrap_or_default();
    IndexProblem {
        key: format!("{parent}.{name}"),
        message: format!("unknown setting `{parent}.{name}`; it was ignored{hint}"),
        line: None,
    }
}

/// The `settings:` block of `index.yaml`, as written. [`crate::settings`]
/// validates it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Settings {
    /// Check IDs to run when a front end is not asked for specific ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<String>,
    /// Checks to run in addition to `checks` (or the default set), such as
    /// the opt-in `ears-lint` and `code-coverage`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enable: Vec<String>,
    /// The lowest severity that fails `lidc check` when `--fail-on` is not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_on: Option<String>,
    /// A baseline file, relative to the project root, whose findings every
    /// front end sets aside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<String>,
    /// JUnit XML results (paths or globs relative to the project root) whose
    /// test cases every front end joins to spec citations, for `proven-coverage`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<String>,
    /// A git revision every front end compares the project with, for `lost-links`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Options of the opt-in `ears-lint` check.
    #[serde(default, skip_serializing_if = "EarsLintSettings::is_empty")]
    pub ears_lint: EarsLintSettings,
}

impl Settings {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.checks.is_empty()
            && self.enable.is_empty()
            && self.fail_on.is_none()
            && self.baseline.is_none()
            && self.results.is_empty()
            && self.base.is_none()
            && self.ears_lint.is_empty()
    }
}

/// The `settings.ears_lint` block of `index.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EarsLintSettings {
    /// Words and phrases a spec line should not use, such as `fast`; matched
    /// as whole words, ignoring case. Empty by default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub imprecise_terms: Vec<String>,
}

impl EarsLintSettings {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.imprecise_terms.is_empty()
    }
}

/// An `index.yaml` entry the loader repaired. See [`ArrowIndex::problems`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexProblem {
    /// The YAML path, such as `arrows.auth.status` or `taxonomy.core`.
    pub key: String,
    pub message: String,
    /// 1-based line in `index.yaml` of the key, or of the nearest enclosing
    /// key written there (a segment with no `status` gives the segment's
    /// line); `None` when not even the top-level key is found.
    pub line: Option<usize>,
}

/// Kind of relationship represented by an [`Edge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    /// `from` blocks `to` (i.e. `to` is `blockedBy: [from]`).
    Blocks,
    /// `from.merged_into = to` (only when `from.status == Merged`).
    MergedInto,
}

/// Directed relationship between two segments. Computed view — not stored
/// in the YAML directly; produced from `Segment::blocks` and `merged_into`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Edge {
    pub from: SegmentId,
    pub to: SegmentId,
    pub kind: EdgeKind,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn seg(id: &str) -> SegmentId {
        SegmentId::parse(id).unwrap()
    }

    #[test]
    fn segment_with_only_required_fields_constructs() {
        let s = Segment {
            status: Status::Unmapped,
            sampled: None,
            audited: None,
            audited_sha: None,
            blocks: vec![],
            blocked_by: vec![],
            detail: PathBuf::from("auth.md"),
            next: None,
            drift: None,
            merged_into: None,
            children: vec![],
            parent: None,
        };
        assert_eq!(s.status, Status::Unmapped);
    }

    #[test]
    fn arrow_index_serializes_to_yaml_shape() {
        // Construct a minimal ArrowIndex; serialize as JSON (cheap; YAML
        // uses the same serde data model) and assert the field names
        // match the upstream YAML schema.
        let mut arrows = BTreeMap::new();
        arrows.insert(
            seg("linked-intent-dev"),
            Segment {
                status: Status::Mapped,
                sampled: Some(NaiveDate::from_ymd_opt(2026, 5, 5).unwrap()),
                audited: None,
                audited_sha: None,
                blocks: vec![seg("lid-coach")],
                blocked_by: vec![],
                detail: PathBuf::from("linked-intent-dev.md"),
                next: None,
                drift: None,
                merged_into: None,
                children: vec![],
                parent: None,
            },
        );
        let idx = ArrowIndex {
            problems: Vec::new(),
            settings: crate::model::Settings::default(),
            schema_version: 1,
            last_updated: None,
            taxonomy: BTreeMap::new(),
            arrows,
            unmapped: Unmapped::default(),
        };
        let json = serde_json::to_value(&idx).unwrap();
        assert_eq!(json["schema_version"], 1);
        assert_eq!(
            json["arrows"]["linked-intent-dev"]["status"],
            serde_json::Value::String("MAPPED".into())
        );
        // blockedBy is empty → skipped during serialization
        assert!(json["arrows"]["linked-intent-dev"]["blockedBy"].is_null());
        assert_eq!(
            json["arrows"]["linked-intent-dev"]["blocks"],
            serde_json::json!(["lid-coach"])
        );
    }

    #[test]
    fn arrow_index_round_trips_through_json() {
        let mut arrows = BTreeMap::new();
        arrows.insert(
            seg("auth"),
            Segment {
                status: Status::Ok,
                sampled: Some(NaiveDate::from_ymd_opt(2026, 1, 1).unwrap()),
                audited: Some(NaiveDate::from_ymd_opt(2026, 2, 1).unwrap()),
                audited_sha: Some(GitSha::parse("a1b2c3d").unwrap()),
                blocks: vec![],
                blocked_by: vec![seg("session")],
                detail: PathBuf::from("auth.md"),
                next: Some("write tests".into()),
                drift: None,
                merged_into: None,
                children: vec![],
                parent: None,
            },
        );
        let idx = ArrowIndex {
            problems: Vec::new(),
            settings: crate::model::Settings::default(),
            schema_version: 1,
            last_updated: Some(NaiveDate::from_ymd_opt(2026, 5, 18).unwrap()),
            taxonomy: BTreeMap::from([("core".to_owned(), vec![seg("auth")])]),
            arrows,
            unmapped: Unmapped::default(),
        };

        let json = serde_json::to_string(&idx).unwrap();
        let back: ArrowIndex = serde_json::from_str(&json).unwrap();
        assert_eq!(back, idx);
    }

    #[test]
    fn status_round_trips_each_variant() {
        for v in [
            Status::Unmapped,
            Status::Mapped,
            Status::Audited,
            Status::Ok,
            Status::Partial,
            Status::Broken,
            Status::Stale,
            Status::Obsolete,
            Status::Merged,
        ] {
            let s = serde_json::to_string(&v).unwrap();
            let back: Status = serde_json::from_str(&s).unwrap();
            assert_eq!(v, back);
        }
    }

    #[test]
    fn status_from_str_accepts_every_status_in_any_case() {
        assert_eq!(Status::ALL.len(), 9);
        for v in Status::ALL {
            let upper = v.as_str();
            assert_eq!(upper.parse::<Status>().unwrap(), v);
            assert_eq!(upper.to_lowercase().parse::<Status>().unwrap(), v);
            let mixed: String = upper
                .chars()
                .enumerate()
                .map(|(i, c)| {
                    if i % 2 == 0 {
                        c
                    } else {
                        c.to_ascii_lowercase()
                    }
                })
                .collect();
            assert_eq!(mixed.parse::<Status>().unwrap(), v);
        }
    }

    #[test]
    fn status_from_str_rejects_unknown_with_uppercased_input() {
        let err = "nope".parse::<Status>().unwrap_err();
        assert_eq!(err, ParseStatusError("NOPE".to_owned()));
        assert_eq!(err.to_string(), "invalid status: NOPE");
    }

    #[test]
    fn status_all_is_in_declaration_order() {
        let names: Vec<&str> = Status::ALL.iter().map(|s| s.as_str()).collect();
        assert_eq!(
            names,
            [
                "UNMAPPED", "MAPPED", "AUDITED", "OK", "PARTIAL", "BROKEN", "STALE", "OBSOLETE",
                "MERGED"
            ]
        );
    }

    #[test]
    fn status_as_str_matches_serde_representation() {
        for v in [
            Status::Unmapped,
            Status::Mapped,
            Status::Audited,
            Status::Ok,
            Status::Partial,
            Status::Broken,
            Status::Stale,
            Status::Obsolete,
            Status::Merged,
        ] {
            let serde_form = serde_json::to_string(&v).unwrap();
            let serde_str = serde_form.trim_matches('"');
            assert_eq!(v.as_str(), serde_str, "as_str vs serde mismatch for {v:?}");
            assert_eq!(
                v.to_string(),
                serde_str,
                "Display vs serde mismatch for {v:?}"
            );
        }
    }

    #[test]
    fn status_serializes_as_screaming_snake() {
        assert_eq!(serde_json::to_string(&Status::Ok).unwrap(), "\"OK\"");
        assert_eq!(
            serde_json::to_string(&Status::Mapped).unwrap(),
            "\"MAPPED\""
        );
        assert_eq!(
            serde_json::to_string(&Status::Merged).unwrap(),
            "\"MERGED\""
        );
    }

    #[test]
    fn edge_kind_serializes_as_snake_case() {
        assert_eq!(
            serde_json::to_string(&EdgeKind::Blocks).unwrap(),
            "\"blocks\""
        );
        assert_eq!(
            serde_json::to_string(&EdgeKind::MergedInto).unwrap(),
            "\"merged_into\""
        );
    }
}
