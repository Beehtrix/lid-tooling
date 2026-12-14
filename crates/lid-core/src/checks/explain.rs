//! What each check guards and how to clear its findings, for `lidc explain`
//! and the `lid://checks/<id>` MCP resources.
//!
//! `docs/checks.md` is the published form of the same text. A test below
//! keeps them in step, so a change to one fails until the other follows.

use super::CheckId;

/// One check's explanation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Explanation {
    pub id: CheckId,
    /// Default severities, as listed in `docs/checks.md` ("error, warning").
    pub severity: &'static str,
    /// One line: what the check verifies.
    pub summary: &'static str,
    /// What it guards, examples and the fix, as in `docs/checks.md`.
    pub details: &'static str,
}

impl CheckId {
    /// Every check, in the order `docs/checks.md` lists them.
    pub const ALL: [Self; 19] = [
        Self::Schema,
        Self::Dag,
        Self::ReferenceCoherence,
        Self::ImplementingArtifacts,
        Self::SpecIdFormat,
        Self::ReverseOrphan,
        Self::Coverage,
        Self::SpecStatusCounts,
        Self::Staleness,
        Self::Orphan,
        Self::LldDecisions,
        Self::DecisionsStructure,
        Self::PathCoherentPrefix,
        Self::MisplacedEars,
        Self::ArrowDocStructure,
        Self::EarsLint,
        Self::CodeCoverage,
        Self::LostLinks,
        Self::ProvenCoverage,
    ];

    /// What this check verifies, its severity and how to fix its findings.
    #[must_use]
    #[allow(clippy::too_many_lines)] // one arm of text per check
    pub const fn explain(self) -> Explanation {
        let (severity, summary, details) = match self {
            Self::Schema => (
                "error, warning",
                "Every segment named in `index.yaml` exists, and every `detail:` path is an arrow doc",
                "Every segment named in `blocks`, `blockedBy`, `children`, `parent`, `merged_into` or `taxonomy` must exist in \
`arrows`, and every `detail:` path must point at an arrow doc under `docs/arrows/`. A `MERGED` segment needs a \
`merged_into` (error). `merged_into` on a segment that is not `MERGED` is a warning. A missing or unknown \
`status` loads as `UNMAPPED`, and a `taxonomy` cluster that is neither a list of segment names nor `standalone` is \
ignored; each is reported here (error) instead of stopping the load, as are a `settings` entry \
that cannot be used and a `segments:` map written in place of `arrows:`. \
A symlink with a visible name that leads outside the project or to a hidden path, and an \
arrow doc's `### HLD`, `### LLD` or `### EARS` reference that does, are not loaded; each is a warning here that \
names the link, or the reference as written, and never what it leads to.\n\n\
**Fix:** correct the segment name, path, status or cluster, or add the missing segment. For a link or reference \
that was not loaded, copy the file into the project, or remove the link or reference.",
            ),
            Self::Dag => (
                "error",
                "The `blocks` graph has no cycles",
                "The `blocks` edges must not form a cycle, and a segment must not block itself. Each cycle is reported once, with the \
segments in it.\n\n\
**Fix:** remove one of the `blocks` edges in the cycle. Usually one of them should be a `children` relation instead.",
            ),
            Self::ReferenceCoherence => (
                "error",
                "Every path under an arrow doc's `## References` exists",
                "Every path listed under an arrow doc's `## References`, as `###` bullets (`### HLD`, `### LLD`, `### EARS`, `### Tests`, \
`### Code`) or as rows of a references table, must exist. For `path.md §Section`, only the path is checked. An HLD, LLD or \
EARS path that discovery refuses is not checked here, so its existence is never probed; [`schema`](#schema) reports it.\n\n\
**Fix:** correct the path, or remove its bullet or table entry if the file is gone.",
            ),
            Self::ImplementingArtifacts => (
                "error",
                "Every path in a spec file's `**Implementing artifacts**:` list exists",
                "A spec file can list the files that implement it under `**Implementing artifacts**:`. Each of those paths must exist.\n\n\
**Fix:** correct the path, or remove it from the list if the file is gone.",
            ),
            Self::SpecIdFormat => (
                "error, warning",
                "Spec lines are well formed, IDs are unique, and IDs carry the file's prefix",
                "- **Error:** a line that looks like a spec but does not match the exact form, such as an indented line, `- [X]` or \
`**AUTH-004:**` with the colon inside the bold. Such a line is not loaded, so without this check it would silently \
vanish.\n\
- **Error:** the same ID defined twice in the project.\n\
- **Warning:** an ID that does not start with the `prefix:` declared at the top of its spec file.\n\n\
The exact form is in [Project layout](project-layout.md).\n\n\
**Fix:** rewrite the line in the exact form, give one of two specs that share an ID the next free one (`lidc \
next-id`), and make the ID and the file's `prefix:` agree.",
            ),
            Self::ReverseOrphan => (
                "error",
                "Every spec cited from tests or code is defined",
                "Every spec ID cited from a test or code file must be defined in a spec file. Citations in other files, such as \
Markdown notes, are not checked.\n\n\
**Fix:** add the spec, correct the ID, or delete the citation. In your editor, the quick fix adds the ID to the spec \
file that owns its prefix.",
            ),
            Self::Coverage => (
                "warning",
                "Every implemented `[x]` spec is cited by a test",
                "Every spec marked `[x]` must be cited by at least one **test**. A citation from code alone does not count, because it \
shows where a spec is implemented, not that it works.\n\n\
**Fix:** cite the spec from a test that exercises it. If it is not implemented after all, mark it `[ ]`. The editor \
offers that quick fix when nothing cites the spec.",
            ),
            Self::SpecStatusCounts => (
                "warning",
                "No open `[ ]` or deferred `[D]` spec is cited by tests or code",
                "An open `[ ]` or deferred `[D]` spec that tests or code already cite is probably implemented, and its marker is out of \
date.\n\n\
**Fix:** mark it `[x]` (the editor's quick fix), or remove the citations.",
            ),
            Self::Staleness => (
                "error, warning",
                "No implemented spec, or test citing it, changed since `lidc stamp` recorded it",
                "Runs when `docs/arrows/stamps.yaml` exists, and reports nothing otherwise. An `[x]` marker and a citing test say \
nothing about whether either changed since someone judged that the test checks the spec. `lidc stamp` records, for \
each spec, a hash of its text and of the block of every test that cites it, with a verdict. This check hashes them \
again: a stamped `[x]` spec whose hash differs is a warning, as is a stamp whose spec is no longer defined or no longer \
`[x]`. Moving or re-indenting a test block keeps its hash. A stamps file that cannot be read is an error. In the \
editor, the open files are read as they are, unsaved edits included, so editing a stamped spec or a test block citing \
it shows the warning at once and undoing the edit clears it.\n\n\
**Fix:** review the spec and its tests, then run `lidc stamp ID` to record the new hash; remove an obsolete stamp from \
the file.",
            ),
            Self::Orphan => (
                "warning",
                "Every design doc and spec file is referenced from an arrow doc",
                "Every design doc (`*-design.md`) and spec file (`*-specs.md`) under `docs/intent/` must be listed under some arrow \
doc's `## References`. Otherwise nothing leads to it.\n\n\
**Fix:** add the file to its segment's arrow doc, under `### LLD` or `### EARS`, or as an `LLD`/`EARS` row of its references table.",
            ),
            Self::LldDecisions => (
                "warning, info",
                "Every design doc records its decisions",
                "A design doc should have a `## Decisions & Alternatives` table with at least one row (warning). A table with only \
its header row, as `lidc init` scaffolds it, is an info instead, so a fresh project passes `--fail-on warning`. A \
segment with a non-empty `decisions/` folder is exempt. When more than half the rows are marked `[inferred]`, an info \
says so: the decisions were reconstructed from the code, not recorded when they were made.\n\n\
**Fix:** add a row for each decision the design makes: what was decided, what was chosen, the alternatives and \
why. Check rows marked `[inferred]` with the people who made the decisions, and drop the marker once they are \
confirmed.",
            ),
            Self::DecisionsStructure => (
                "warning",
                "Decision docs have a title, belong to a segment and cite no specs",
                "A decision doc, in `docs/decisions/` or `docs/intent/<segment>/decisions/`, must have an H1 title, its folder must be a \
segment that exists, and it must not cite specs with `@spec`.\n\n\
**Fix:** give the doc a `# Title`, move it to `docs/decisions/` or the folder of a segment in `index.yaml`, and \
cite the specs from tests or code instead.",
            ),
            Self::PathCoherentPrefix => (
                "warning",
                "A spec file's declared prefix matches its design doc's `prefix:`, or its folder path when the design doc declares none",
                "A spec file's declared `prefix:` should match the prefix its folder implies: `AUTH` for `docs/intent/auth/`, and \
`PAYMENT-GATEWAY` for `docs/intent/payment/gateway/`.\n\n\
**Fix:** change the `prefix:`, or move the file to the folder that matches it.",
            ),
            Self::MisplacedEars => (
                "warning",
                "Spec lines live in spec files, not in design docs",
                "Spec lines in a design doc (`*-design.md`) or in `docs/high-level-design.md` are reported. Spec lines are only \
loaded from spec files, so these are invisible to every other check.\n\n\
**Fix:** move the lines to the segment's `-specs.md` file.",
            ),
            Self::ArrowDocStructure => (
                "info",
                "`## References` subsections have names the tools recognise",
                "The tools recognise a `###` subsection under `## References` by its first word: `HLD`, `LLD`, `EARS`, `Tests` or \
`Code`. A heading such as `### Tests / Evals` is fine. A heading with an unknown first word, or one that names two \
sections, is reported, and its paths do not count for anything.\n\n\
**Fix:** start the heading with `HLD`, `LLD`, `EARS`, `Tests` or `Code`, and split a heading that names two \
sections into two.",
            ),
            Self::EarsLint => (
                "warning",
                "Spec lines are in an EARS form, state one obligation and avoid the project's imprecise terms",
                "Opt-in: it runs only when named in `settings.enable`, `settings.checks`, `--only` or the `checks` parameter of `lid_check`. Each \
spec line, ignoring a trailing marker such as `(eval)` or `*(eval)*`, is checked three ways:\n\n\
- **EARS form:** the text starts with `The`, `When`, `While`, `Where` or `If` and contains `shall`, both in any case \
(`SHALL` counts), as in `When …, the system shall …`. Clauses can be chained: `While …, when …, the system shall …`.\n\
- **One obligation:** `shall` appears once, in any case. A line with two states two requirements.\n\
- **Imprecise terms:** no term listed in `settings.ears_lint.imprecise_terms` appears in the text, matched as a whole \
word or phrase, ignoring case. There is no default list.\n\n\
**Fix:** rewrite the line in an EARS form, split it into one spec per `shall`, or replace the term with a condition a \
test can check.",
            ),
            Self::CodeCoverage => (
                "warning",
                "Every implemented `[x]` spec is cited by code",
                "Opt-in: it runs only when named in `settings.enable`, `settings.checks`, `--only` or the `checks` parameter of `lid_check`. Every \
spec marked `[x]` must be cited by at least one **code** file. A citation from a test alone does not count, because it \
shows that a spec works, not where it is implemented. Together with `coverage`, it requires both.\n\n\
**Fix:** cite the spec with `@spec` from the code that implements it. If it is not implemented after all, mark it \
`[ ]`.",
            ),
            Self::LostLinks => (
                "warning",
                "No implemented, cited spec lost its marker or its last citation since a base revision",
                "Runs only with `lidc check --base REV`, the `base` parameter of `lid_check` or \
`settings.base`, which compare the project with the same project at a git revision. A spec that was marked `[x]` and cited by a test or code at the base is reported \
when nothing cites it now and either it is now `[ ]` or `[D]`, or no spec file defines it any more. Every other check \
accepts both changes, so without this one a lost link goes unnoticed. LID allows removing specs that are no longer \
wanted, so these are warnings.\n\n\
**Fix:** restore the `[x]` marker or the spec, and a citation, if the behaviour is still wanted. Otherwise accept the \
removal, or record the warning in a baseline.",
            ),
            Self::ProvenCoverage => (
                "error, warning",
                "Every implemented, test-cited spec has a passing test in the test run's JUnit results",
                "Runs only with `lidc check --results GLOB`, the `results` parameter of `lid_check` or \
`settings.results`, which read the JUnit XML reports a test run wrote. `coverage` accepts a spec once a test file cites it, though that test may be skipped, \
never run, or failing. This check joins each `[x]` spec's test citations to the test cases reported for those files: \
a case whose `file` attribute is the cited file's path, or a `/`-bounded suffix of it, or, without a `file`, whose \
`classname`, split at `.`, `::` and `$`, has leading parts that read as a path end the path without its extension \
(so a nested class or a pytest test class still names its file), or is a cargo-nextest binary ID `CRATE::BIN` for a \
path ending `CRATE/tests/BIN.rs`. Within a file, each citation is joined \
to its own test where it can be: the test named on the citation's line or on the first line under it past attributes \
and decorators (`fn`, `def`, `func`, `fun` or `void` NAME, or `it(\"…\")` / `test(\"…\")`); citations stacked on \
consecutive comment lines share the test under the last. Its cases are those whose `name` is NAME, ends with it after `::`, \
`.`, `/` or a space, or adds parameters (`NAME[1]`, `NAME()`, `NAME/sub`), keeping the shortest such names and any longer one under another group's prefix (`admin saves` beside `user saves`). When the \
line is a group (`describe(`, `mod`, `class`) or no case names the test, every case of the file counts, and a failure \
says \"matched by file\". A failing case is an error. No matching \
case, or only skipped ones, is a warning. A passing case and no failing one proves the spec. Specs no test cites are \
left to `coverage`.\n\n\
**Fix:** fix the failing test or the code it exercises; for a warning, make sure the citing tests run and that their \
report is among the results.",
            ),
        };
        Explanation {
            id: self,
            severity,
            summary,
            details,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    const CHECKS_MD: &str = include_str!("../../../../docs/checks.md");

    fn squash(s: &str) -> String {
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// The section of docs/checks.md headed by the check ID, up to the next heading.
    fn section(id: &str) -> String {
        let head = format!("### `{id}`");
        let start = CHECKS_MD
            .find(&head)
            .unwrap_or_else(|| panic!("no section {head}"));
        let body = &CHECKS_MD[start + head.len()..];
        let end = body.find("\n#").unwrap_or(body.len());
        body[..end].to_owned()
    }

    #[test]
    fn all_lists_every_check_once() {
        let set: BTreeSet<CheckId> = CheckId::ALL.into_iter().collect();
        assert_eq!(set.len(), CheckId::ALL.len());
        for id in CheckId::ALL {
            assert_eq!(id.as_str().parse::<CheckId>().unwrap(), id);
        }
        // Every check the engine runs has an entry, so a new check without
        // an explanation fails here.
        for check in crate::checks::all_checks() {
            assert!(
                set.contains(&check.id()),
                "{} missing from CheckId::ALL",
                check.id()
            );
        }
    }

    #[test]
    fn every_explanation_says_how_to_fix_its_findings() {
        for id in CheckId::ALL {
            assert!(id.explain().details.contains("**Fix:**"), "{id}");
        }
    }

    #[test]
    fn explanations_match_docs_checks_md() {
        for id in CheckId::ALL {
            let e = id.explain();
            assert_eq!(
                squash(&section(id.as_str())),
                squash(e.details),
                "docs/checks.md §{} and CheckId::explain differ",
                id.as_str()
            );
            let row = CHECKS_MD
                .lines()
                .find(|l| l.starts_with(&format!("| [`{}`]", id.as_str())))
                .unwrap_or_else(|| panic!("no table row for {}", id.as_str()));
            let cells: Vec<&str> = row.split('|').map(str::trim).collect();
            assert_eq!(cells[2], e.severity, "severity of {}", id.as_str());
            assert_eq!(cells[3], e.summary, "summary of {}", id.as_str());
        }
    }
}
