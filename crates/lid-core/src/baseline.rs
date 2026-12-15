//! Baselines: the findings a project has accepted for now, so a gate can
//! fail only on new ones.
//!
//! A finding is matched by its check, its root-relative path and its spec
//! ID, so findings that only move within a file, or whose message a later
//! release rewords, still match. A finding with no spec ID, or from
//! `ears-lint` (which can report several problems with one spec), is matched
//! by its message too, with line numbers removed. Each entry carries a count: two identical
//! findings in one file need two entries' worth of count to be baselined.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::checks::{CheckId, Finding};

/// The only baseline format this version reads and writes.
pub const BASELINE_VERSION: u32 = 1;

/// Why a baseline file could not be used.
#[derive(Debug, thiserror::Error)]
pub enum BaselineError {
    #[error("baseline is not valid JSON in the expected shape: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("baseline version {found} is not supported (supported: {BASELINE_VERSION})")]
    UnsupportedVersion { found: u32 },
}

/// A recorded set of findings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Baseline {
    pub version: u32,
    pub findings: Vec<BaselineEntry>,
}

/// One recorded finding, `count` times over.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BaselineEntry {
    pub check: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<String>,
    /// The finding's message, with line numbers replaced by `N`.
    pub message: String,
    pub count: usize,
}

/// Findings, or items that each carry one, split by a baseline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split<T = Finding> {
    /// Findings the baseline does not cover, in their original order.
    pub new: Vec<T>,
    /// How many findings the baseline covered.
    pub baselined: usize,
    /// How many recorded findings of the checks that ran no longer occur:
    /// the baseline can shrink.
    pub resolved: usize,
}

type Key = (String, Option<String>, Option<String>, String);

static LINE_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    #[allow(clippy::expect_used)]
    Regex::new(r"\b(lines?) \d+(?:[-–]\d+)?").expect("valid regex")
});

/// `path` relative to `root` and `/`-separated; a path outside `root` as it is.
pub(crate) fn root_relative(path: &Path, root: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.to_string_lossy().replace('\\', "/")
}

/// `message` without the `root/` (or `root\`) prefix of the paths it names.
/// Only a root that starts a path is stripped, not one inside a longer path
/// such as `/backup/repo/x` for root `/repo`.
pub(crate) fn strip_root(message: &str, root: &Path) -> String {
    let root = root.to_string_lossy();
    let starts_path = |at: usize| {
        message[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || "/\\._-~".contains(c)))
    };
    let mut out = String::with_capacity(message.len());
    let mut rest = 0;
    for (at, _) in message.match_indices(root.as_ref()) {
        let end = at + root.len();
        if at < rest || !starts_path(at) || !message[end..].starts_with(['/', '\\']) {
            continue;
        }
        out.push_str(&message[rest..at]);
        rest = end + 1;
    }
    out.push_str(&message[rest..]);
    out
}

fn key(f: &Finding, root: &Path) -> Key {
    let path = f.location.as_ref().map(|l| root_relative(&l.path, root));
    let message = strip_root(&f.message, root);
    let message = LINE_NUMBER.replace_all(&message, "$1 N").into_owned();
    (
        f.check.as_str().to_owned(),
        path,
        f.spec.as_ref().map(ToString::to_string),
        message,
    )
}

/// The part of a key two findings must share to match: the message counts
/// only when the spec ID cannot tell findings apart, because there is none
/// or because the check reports several things about one spec.
fn match_key((check, path, spec, message): Key) -> Key {
    let message = if spec.is_some() && check != CheckId::EarsLint.as_str() {
        String::new()
    } else {
        message
    };
    (check, path, spec, message)
}

/// A stable ID for `f`: a hash of what a baseline matches it on, so it stays
/// the same when the finding moves to another line or `root` moves. Findings
/// a baseline would count as copies of one another share an ID.
#[must_use]
pub fn finding_id(f: &Finding, root: &Path) -> String {
    let (check, path, spec, message) = match_key(key(f, root));
    let mut h = crate::stamp::Fnv1a::default();
    for part in [Some(check), path, spec, Some(message)] {
        match part {
            Some(text) => {
                h.write(b"\x01");
                h.write(text.as_bytes());
            }
            None => h.write(b"\x00"),
        }
    }
    h.hex()
}

/// [`finding_id`] for each of `findings`, in order, made unique: the second
/// and later copies of a finding, in line order, get `-2`, `-3`, ….
///
/// Pass every finding, before a baseline sets any aside, so that a copy's
/// suffix does not depend on whether a baseline is applied: [`with_ids`]
/// does, for pairs to split with [`Baseline::split_by`].
#[must_use]
pub fn finding_ids(findings: &[Finding], root: &Path) -> Vec<String> {
    let base: Vec<String> = findings.iter().map(|f| finding_id(f, root)).collect();
    let mut order: Vec<usize> = (0..findings.len()).collect();
    order.sort_by(|&a, &b| {
        let line = |i: usize| findings[i].location.as_ref().and_then(|l| l.line);
        (&base[a], line(a), &findings[a].message).cmp(&(&base[b], line(b), &findings[b].message))
    });
    let mut out = base.clone();
    let mut copy = 1;
    for (k, &i) in order.iter().enumerate() {
        copy = if k > 0 && base[order[k - 1]] == base[i] {
            copy + 1
        } else {
            1
        };
        if copy > 1 {
            out[i] = format!("{}-{copy}", base[i]);
        }
    }
    out
}

/// Each of `findings` paired with its [`finding_ids`] ID, numbered over all
/// of them. Split the pairs with [`Baseline::split_by`], so a finding keeps
/// the ID it has without a baseline.
#[must_use]
pub fn with_ids(findings: Vec<Finding>, root: &Path) -> Vec<(String, Finding)> {
    finding_ids(&findings, root)
        .into_iter()
        .zip(findings)
        .collect()
}

impl Baseline {
    /// A baseline that records every finding in `findings`.
    #[must_use]
    pub fn from_findings(findings: &[Finding], root: &Path) -> Self {
        let mut counts: BTreeMap<Key, usize> = BTreeMap::new();
        for f in findings {
            *counts.entry(key(f, root)).or_default() += 1;
        }
        Self {
            version: BASELINE_VERSION,
            findings: counts
                .into_iter()
                .map(|((check, path, spec, message), count)| BaselineEntry {
                    check,
                    path,
                    spec,
                    message,
                    count,
                })
                .collect(),
        }
    }

    /// Read a baseline from its JSON text.
    ///
    /// # Errors
    /// [`BaselineError::Parse`] when the text is not a baseline, and
    /// [`BaselineError::UnsupportedVersion`] for another format version.
    pub fn parse(text: &str) -> Result<Self, BaselineError> {
        let baseline: Self = serde_json::from_str(text)?;
        if baseline.version != BASELINE_VERSION {
            return Err(BaselineError::UnsupportedVersion {
                found: baseline.version,
            });
        }
        Ok(baseline)
    }

    /// The baseline as pretty-printed JSON, ending in a newline.
    ///
    /// # Errors
    /// Only if serialisation fails, which plain strings and counts cannot.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self).map(|s| s + "\n")
    }

    /// Split `findings`, the output of the checks in `ran`, into those the
    /// baseline covers and the new ones. Entries of checks outside `ran`
    /// are not counted as resolved: they were not looked for.
    #[must_use]
    pub fn split(&self, findings: Vec<Finding>, root: &Path, ran: &BTreeSet<CheckId>) -> Split {
        self.split_by(findings, |f| f, root, ran)
    }

    /// [`Baseline::split`] for items that each carry a finding, such as a
    /// finding paired with its [`finding_ids`] ID: each kept item stays
    /// whole, in its original order.
    #[must_use]
    pub fn split_by<T>(
        &self,
        items: Vec<T>,
        finding: impl Fn(&T) -> &Finding,
        root: &Path,
        ran: &BTreeSet<CheckId>,
    ) -> Split<T> {
        let mut left: BTreeMap<Key, usize> = BTreeMap::new();
        for e in &self.findings {
            *left
                .entry(match_key((
                    e.check.clone(),
                    e.path.clone(),
                    e.spec.clone(),
                    e.message.clone(),
                )))
                .or_default() += e.count;
        }
        let mut new = Vec::new();
        let mut baselined = 0;
        for item in items {
            match left.get_mut(&match_key(key(finding(&item), root))) {
                Some(n) if *n > 0 => {
                    *n -= 1;
                    baselined += 1;
                }
                _ => new.push(item),
            }
        }
        let resolved = left
            .iter()
            .filter(|((check, ..), _)| check.parse().is_ok_and(|id| ran.contains(&id)))
            .map(|(_, n)| n)
            .sum();
        Split {
            new,
            baselined,
            resolved,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::checks::{Category, Location, Severity};
    use crate::model::SpecId;

    fn finding(path: &str, line: usize, message: &str) -> Finding {
        Finding {
            check: CheckId::ReverseOrphan,
            severity: Severity::Error,
            category: Category::Orphans,
            message: message.to_owned(),
            location: Some(Location {
                path: PathBuf::from("/repo").join(path),
                line: Some(line),
            }),
            spec: Some(SpecId::parse("AUTH-009").unwrap()),
            remediation: None,
            related: Vec::new(),
        }
    }

    fn root() -> &'static Path {
        Path::new("/repo")
    }

    fn ran() -> BTreeSet<CheckId> {
        BTreeSet::from([CheckId::ReverseOrphan])
    }

    #[test]
    fn a_finding_id_survives_a_move_and_tells_specs_apart() {
        let id = |f: &Finding| finding_id(f, root());
        let here = finding("/repo/src/a.rs", 3, "spec `AUTH-001` is not covered");
        let mut moved = finding("/repo/src/a.rs", 9, "spec `AUTH-001` is not covered");
        assert_eq!(id(&here), id(&moved));
        assert_eq!(id(&here).len(), 16);
        assert_eq!(
            id(&here),
            id(&here.clone().relative_to(root())),
            "an already relative finding has the same id"
        );
        moved.spec = Some(SpecId::parse("AUTH-002").unwrap());
        assert_ne!(id(&here), id(&moved));
        let elsewhere = finding("/repo/src/b.rs", 3, "spec `AUTH-001` is not covered");
        assert_ne!(id(&here), id(&elsewhere));
        assert_eq!(
            finding_id(&here, root()),
            finding_id(
                &finding("/other/src/a.rs", 3, "spec `AUTH-001` is not covered"),
                Path::new("/other")
            ),
            "the same finding in a project at another path"
        );
    }

    #[test]
    fn copies_of_a_finding_get_numbered_ids_in_line_order() {
        let later = finding("src/a.rs", 9, "x");
        let first = finding("src/a.rs", 3, "x");
        let other = finding("src/b.rs", 3, "x");
        let ids = finding_ids(&[later.clone(), first.clone(), other.clone()], root());
        let base = finding_id(&first, root());
        assert_eq!(ids, [format!("{base}-2"), base, finding_id(&other, root())]);
    }

    #[test]
    fn the_root_is_stripped_before_either_separator() {
        assert_eq!(
            strip_root(
                r"see C:\proj\docs\a.md and C:\proj/b.md",
                Path::new(r"C:\proj")
            ),
            r"see docs\a.md and b.md"
        );
    }

    #[test]
    fn strip_root_only_removes_the_root_at_a_path_start() {
        let root = Path::new("/repo");
        assert_eq!(
            strip_root("see /backup/repo/x.md", root),
            "see /backup/repo/x.md"
        );
        assert_eq!(
            strip_root("/repo/a.md, `/repo/b.md` and (/repo/c.md)", root),
            "a.md, `b.md` and (c.md)"
        );
        assert_eq!(
            strip_root("see /repository/x.md", root),
            "see /repository/x.md"
        );
    }

    #[test]
    fn a_finding_that_moves_lines_stays_baselined() {
        let before = vec![finding("src/a.rs", 3, "`AUTH-009` is cited here (line 3)")];
        let baseline = Baseline::from_findings(&before, root());
        let after = vec![finding("src/a.rs", 9, "`AUTH-009` is cited here (line 9)")];

        let split = baseline.split(after, root(), &ran());

        assert_eq!(
            (split.new.len(), split.baselined, split.resolved),
            (0, 1, 0)
        );
    }

    #[test]
    fn a_reworded_message_still_matches_when_the_finding_names_a_spec() {
        let baseline = Baseline::from_findings(&[finding("src/a.rs", 3, "old wording")], root());

        let split = baseline.split(vec![finding("src/a.rs", 3, "new wording")], root(), &ran());
        assert_eq!((split.new.len(), split.baselined), (0, 1));

        let mut no_spec = finding("src/a.rs", 3, "old wording");
        no_spec.spec = None;
        let baseline = Baseline::from_findings(&[no_spec.clone()], root());
        no_spec.message = "new wording".into();
        assert_eq!(baseline.split(vec![no_spec], root(), &ran()).new.len(), 1);
    }

    #[test]
    fn a_different_ears_lint_finding_about_the_same_spec_is_new() {
        let lint = |message: &str| {
            let mut f = finding("specs/a.md", 3, message);
            f.check = CheckId::EarsLint;
            f
        };
        let baseline = Baseline::from_findings(
            &[lint(
                "spec `AUTH-009` uses the imprecise term `fast`; say what it means measurably",
            )],
            root(),
        );

        let split = baseline.split(
            vec![lint(
                "spec `AUTH-009` uses the imprecise term `quickly`; say what it means measurably",
            )],
            root(),
            &BTreeSet::from([CheckId::EarsLint]),
        );

        assert_eq!(
            (split.new.len(), split.baselined, split.resolved),
            (1, 0, 1)
        );
    }

    #[test]
    fn a_second_copy_of_a_baselined_finding_is_new() {
        let one = finding("src/a.rs", 3, "orphan");
        let baseline = Baseline::from_findings(std::slice::from_ref(&one), root());

        let split = baseline.split(
            vec![one.clone(), finding("src/a.rs", 4, "orphan")],
            root(),
            &ran(),
        );

        assert_eq!((split.new.len(), split.baselined), (1, 1));
        assert_eq!(split.new[0].location.as_ref().unwrap().line, Some(4));
    }

    #[test]
    fn split_by_keeps_each_item_with_its_finding() {
        let baseline = Baseline::from_findings(
            &[
                finding("src/a.rs", 3, "orphan"),
                finding("src/c.rs", 1, "orphan"),
            ],
            root(),
        );
        let items = vec![
            ("first", finding("src/a.rs", 3, "orphan")),
            ("second", finding("src/a.rs", 7, "orphan")),
            ("other", finding("src/b.rs", 2, "orphan")),
        ];

        let split = baseline.split_by(items, |(_, f)| f, root(), &ran());

        let kept: Vec<(&str, Option<usize>)> = split
            .new
            .iter()
            .map(|(tag, f)| (*tag, f.location.as_ref().and_then(|l| l.line)))
            .collect();
        assert_eq!(kept, [("second", Some(7)), ("other", Some(2))]);
        assert_eq!((split.baselined, split.resolved), (1, 1));
    }

    #[test]
    fn fixed_findings_are_counted_as_resolved() {
        let baseline = Baseline::from_findings(
            &[
                finding("src/a.rs", 3, "orphan"),
                finding("src/b.rs", 1, "orphan"),
            ],
            root(),
        );

        let split = baseline.split(vec![finding("src/b.rs", 1, "orphan")], root(), &ran());

        assert_eq!(
            (split.new.len(), split.baselined, split.resolved),
            (0, 1, 1)
        );
    }

    #[test]
    fn entries_of_checks_that_did_not_run_are_not_resolved() {
        let mut schema = finding("src/b.rs", 1, "bad schema");
        schema.check = CheckId::Schema;
        let baseline = Baseline::from_findings(&[finding("src/a.rs", 3, "orphan"), schema], root());

        let split = baseline.split(vec![finding("src/a.rs", 3, "orphan")], root(), &ran());

        assert_eq!((split.baselined, split.resolved), (1, 0));
    }

    #[test]
    fn the_file_records_root_relative_paths_and_round_trips() {
        let baseline = Baseline::from_findings(&[finding("src/a.rs", 3, "orphan")], root());
        let text = baseline.to_json().unwrap();

        assert!(text.contains("\"path\": \"src/a.rs\""), "{text}");
        assert!(!text.contains("/repo"), "{text}");
        assert_eq!(Baseline::parse(&text).unwrap(), baseline);
    }

    #[test]
    fn another_format_version_is_refused() {
        let err = Baseline::parse(r#"{"version": 2, "findings": []}"#).unwrap_err();
        assert!(matches!(
            err,
            BaselineError::UnsupportedVersion { found: 2 }
        ));
        assert!(Baseline::parse("not json").is_err());
    }
}
