//! EARS lint (opt-in).
//!
//! A mechanical screen of spec-line wording, run only when a project asks
//! for it (see [`CheckId::is_opt_in`]). Each spec line, after a trailing
//! marker such as `*(eval)*` or `(eval)` is set aside, must:
//!
//! - be in an EARS form: start with `The `, `When `, `While `, `Where ` or
//!   `If ` and contain the word `shall` (clauses may chain, as in
//!   `While …, when …, the … shall …`), both in any case, so RFC 2119's
//!   `SHALL` counts too;
//! - state one obligation: `shall` appears once;
//! - avoid every term listed in `settings.ears_lint.imprecise_terms`,
//!   matched case-insensitively as a whole word or phrase.
//!
//! Every rule a line breaks yields its own Warning at the spec line.

use crate::LidRepo;
use crate::model::{SpecFile, SpecLine};

use super::{Category, Check, CheckId, Finding, Location, Severity};

pub struct EarsLintCheck;

/// The words an EARS requirement may start with, each followed by a space,
/// in lower case: they are matched ignoring case.
const EARS_STARTS: [&str; 5] = ["the ", "when ", "while ", "where ", "if "];

impl Check for EarsLintCheck {
    fn id(&self) -> CheckId {
        CheckId::EarsLint
    }

    fn run(&self, repo: &LidRepo) -> Vec<Finding> {
        let terms: Vec<&str> = repo
            .index
            .settings
            .ears_lint
            .imprecise_terms
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .collect();
        let mut findings = Vec::new();
        for file in &repo.specs {
            for line in &file.specs {
                lint(file, line, &terms, &mut findings);
            }
        }
        findings
    }
}

fn lint(file: &SpecFile, line: &SpecLine, terms: &[&str], out: &mut Vec<Finding>) {
    let text = strip_trailing_markers(&line.text);
    let lower = text.to_lowercase();
    let id = &line.id;
    let shalls = count_whole_word(&lower, "shall");
    if shalls == 0 || !EARS_STARTS.iter().any(|s| lower.starts_with(s)) {
        out.push(finding(
            file,
            line,
            format!(
                "spec `{id}` is not in an EARS form (The … shall …; When/While/Where/If …, the … shall …)"
            ),
            "start with `The`, `When`, `While`, `Where` or `If`, and state the obligation with `shall`",
        ));
    }
    if shalls > 1 {
        out.push(finding(
            file,
            line,
            format!(
                "spec `{id}` has {shalls} obligations (`shall` appears {shalls} times); split it into one spec each"
            ),
            "give each obligation its own spec line and ID",
        ));
    }
    for term in terms {
        if count_whole_word(&lower, &term.to_lowercase()) > 0 {
            out.push(finding(
                file,
                line,
                format!(
                    "spec `{id}` uses the imprecise term `{term}`; say what it means measurably"
                ),
                "replace the term with a condition a test can check, such as a limit or a count",
            ));
        }
    }
}

fn finding(file: &SpecFile, line: &SpecLine, message: String, remediation: &str) -> Finding {
    Finding {
        related: Vec::new(),
        check: CheckId::EarsLint,
        severity: Severity::Warning,
        category: Category::Lint,
        message,
        location: Some(Location {
            path: file.path.clone(),
            line: Some(line.line),
        }),
        spec: Some(line.id.clone()),
        remediation: Some(remediation.to_owned()),
    }
}

/// `text` without trailing markers: a parenthesised word such as `(eval)`,
/// optionally emphasised (`*(eval)*`, `_(eval)_`).
fn strip_trailing_markers(text: &str) -> &str {
    let mut rest = text.trim_end();
    loop {
        let inner = rest.trim_end_matches(['*', '_']);
        let Some(body) = inner.strip_suffix(')') else {
            return rest;
        };
        let Some(open) = body.rfind('(') else {
            return rest;
        };
        let word = &body[open + 1..];
        let is_marker = !word.is_empty()
            && word
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_');
        if !is_marker {
            return rest;
        }
        rest = body[..open].trim_end_matches(['*', '_']).trim_end();
    }
}

/// How many times `needle` appears in `haystack` with no word character
/// (letter, digit or `_`) directly before or after it.
fn count_whole_word(haystack: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    haystack
        .match_indices(needle)
        .filter(|(i, m)| {
            let before = haystack[..*i].chars().next_back();
            let after = haystack[i + m.len()..].chars().next();
            !before.is_some_and(is_word) && !after.is_some_and(is_word)
        })
        .count()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::*;
    use crate::model::{ArrowIndex, EarsLintSettings, Settings, SpecId, SpecStatus, Unmapped};

    fn repo(texts: &[&str], terms: &[&str]) -> LidRepo {
        let root = PathBuf::from("/fake/root");
        let specs = vec![SpecFile {
            path: root.join("docs/intent/auth/auth-specs.md"),
            specs: texts
                .iter()
                .enumerate()
                .map(|(i, t)| SpecLine {
                    id: SpecId::parse(&format!("AUTH-{:03}", i + 1)).unwrap(),
                    status: SpecStatus::Implemented,
                    text: (*t).to_owned(),
                    line: i + 10,
                })
                .collect(),
            implementing_artifacts: vec![],
            lld: None,
            prefix: None,
            malformed: vec![],
        }];
        LidRepo {
            root_hld: None,
            skipped: Vec::new(),
            root,
            index: ArrowIndex {
                problems: Vec::new(),
                settings: Settings {
                    ears_lint: EarsLintSettings {
                        imprecise_terms: terms.iter().map(|t| (*t).to_owned()).collect(),
                    },
                    ..Settings::default()
                },
                schema_version: 2,
                last_updated: None,
                taxonomy: BTreeMap::new(),
                arrows: BTreeMap::new(),
                unmapped: Unmapped::default(),
            },
            specs,
            llds: vec![],
            arrow_docs: vec![],
            citations: vec![],
            decision_docs: vec![],
        }
    }

    fn messages(texts: &[&str], terms: &[&str]) -> Vec<String> {
        EarsLintCheck
            .run(&repo(texts, terms))
            .into_iter()
            .map(|f| f.message)
            .collect()
    }

    #[test]
    fn every_ears_form_passes() {
        let got = messages(
            &[
                "The system shall log in.",
                "When a user logs in, the system shall issue a token.",
                "While offline, the client shall queue writes.",
                "Where SSO is configured, the system shall use it.",
                "If the token expires, then the system shall reject the call.",
            ],
            &[],
        );
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn a_chained_form_passes() {
        let got = messages(
            &["While offline, when a write fails, the client shall retry it."],
            &[],
        );
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn a_line_not_in_ears_form_is_reported_at_the_spec_line() {
        let f = EarsLintCheck.run(&repo(&["Users can log in.", "The system logs in."], &[]));
        assert_eq!(f.len(), 2, "{f:?}");
        assert_eq!(
            f[0].message,
            "spec `AUTH-001` is not in an EARS form (The … shall …; When/While/Where/If …, the … shall …)"
        );
        assert_eq!(f[0].severity, Severity::Warning);
        assert_eq!(f[0].category, Category::Lint);
        assert_eq!(f[0].spec.as_ref().unwrap().as_str(), "AUTH-001");
        let loc = f[0].location.as_ref().unwrap();
        assert_eq!(
            loc.path,
            PathBuf::from("/fake/root/docs/intent/auth/auth-specs.md")
        );
        assert_eq!(loc.line, Some(10));
    }

    #[test]
    fn shall_and_the_ears_starts_match_in_any_case() {
        let got = messages(
            &[
                "The system SHALL log in.",
                "the system Shall log out.",
                "WHEN a user logs in, THE SYSTEM SHALL issue a token.",
                "if the token expires, then the system shall reject the call.",
            ],
            &[],
        );
        assert_eq!(got, Vec::<String>::new());
        assert_eq!(
            messages(&["The system SHALL log in and SHALL log out."], &[]),
            [
                "spec `AUTH-001` has 2 obligations (`shall` appears 2 times); split it into one spec each"
            ]
        );
    }

    #[test]
    fn shall_must_be_a_whole_word() {
        let got = messages(&["The marshall shallow shalls."], &[]);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].contains("not in an EARS form"), "{got:?}");
    }

    #[test]
    fn more_than_one_shall_is_reported() {
        let got = messages(
            &["The system shall log in and shall log out, and it shall audit."],
            &[],
        );
        assert_eq!(
            got,
            [
                "spec `AUTH-001` has 3 obligations (`shall` appears 3 times); split it into one spec each"
            ]
        );
    }

    #[test]
    fn imprecise_terms_match_whole_words_ignoring_case_after_markers() {
        let got = messages(
            &[
                "The system shall be Fast and User-Friendly. *(eval)*",
                "The system shall answer breakfast requests. (eval)",
                "The system shall respond (fast)",
            ],
            &["fast", "user-friendly", "  "],
        );
        assert_eq!(
            got,
            [
                "spec `AUTH-001` uses the imprecise term `fast`; say what it means measurably",
                "spec `AUTH-001` uses the imprecise term `user-friendly`; say what it means measurably",
            ]
        );
    }

    #[test]
    fn no_terms_are_imprecise_by_default() {
        let got = messages(&["The system shall be fast."], &[]);
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn trailing_markers_are_stripped() {
        assert_eq!(
            strip_trailing_markers("The a shall b. *(eval)*"),
            "The a shall b."
        );
        assert_eq!(
            strip_trailing_markers("The a shall b. (eval)"),
            "The a shall b."
        );
        assert_eq!(
            strip_trailing_markers("The a shall b. (eval) _(manual)_"),
            "The a shall b."
        );
        assert_eq!(
            strip_trailing_markers("The a shall b (in ms)"),
            "The a shall b (in ms)"
        );
        assert_eq!(
            strip_trailing_markers("The a shall b. (follow-up) (non_functional)"),
            "The a shall b."
        );
    }

    #[test]
    fn a_marker_only_shall_does_not_count() {
        // `shall` inside a stripped marker is not an obligation.
        let got = messages(&["The system shall log in. (shall)"], &[]);
        assert!(got.is_empty(), "{got:?}");
    }
}
