# Checks

`lid-core` has nineteen checks: fifteen run by default ([`staleness`](#staleness) reports only once specs are stamped), two [opt-in checks](#opt-in-checks) run only when a project asks for them, [`lost-links`](#lost-links) runs only when you compare with a base revision, and [`proven-coverage`](#proven-coverage) only when you pass test results. You get the same findings from every tool: `lidc check` in CI, the
Problems panel and status bar in your editor, `lid_check` for agents, and the status item in Orca. This page lists each
check, what it verifies and how to fix what it reports.

## Severities

| Severity | Meaning | Fails `lidc check`? |
|----------|---------|---------------------|
| **error** | A link is broken: a path, an ID or a reference points at nothing, or the segment graph has a cycle | Yes |
| **warning** | The project is consistent, but a claim in it is out of date or incomplete | Only with `--fail-on warning` |
| **info** | A hint about structure | Only with `--fail-on info` |

`lidc check` exits with status 1 when any finding is at or above `--fail-on`, which defaults to `error`. A project that
cannot be loaded at all is not a finding. It stops the run with status 2: an `index.yaml` that is not valid YAML, that
has the wrong shape (a field of the wrong type, an invalid segment ID, a segment without `detail:`, no
`schema_version`), or whose `schema_version` is not `1` or `2`. The error names the line. An unknown or missing segment status
and a malformed taxonomy cluster do not stop the run: the index loads and `schema` reports them, as it does an
unusable [`settings`](project-layout.md#settings) entry. See
[Exit codes](cli.md).

## All checks

| ID | Severity | What it verifies |
|----|----------|------------------|
| [`schema`](#schema) | error, warning | Every segment named in `index.yaml` exists, and every `detail:` path is an arrow doc |
| [`dag`](#dag) | error | The `blocks` graph has no cycles |
| [`reference-coherence`](#reference-coherence) | error | Every path under an arrow doc's `## References` exists |
| [`implementing-artifacts`](#implementing-artifacts) | error | Every path in a spec file's `**Implementing artifacts**:` list exists |
| [`spec-id-format`](#spec-id-format) | error, warning | Spec lines are well formed, IDs are unique, and IDs carry the file's prefix |
| [`reverse-orphan`](#reverse-orphan) | error | Every spec cited from tests or code is defined |
| [`coverage`](#coverage) | warning | Every implemented `[x]` spec is cited by a test |
| [`spec-status-counts`](#spec-status-counts) | warning | No open `[ ]` or deferred `[D]` spec is cited by tests or code |
| [`staleness`](#staleness) | error, warning | No implemented spec, or test citing it, changed since `lidc stamp` recorded it |
| [`orphan`](#orphan) | warning | Every design doc and spec file is referenced from an arrow doc |
| [`lld-decisions`](#lld-decisions) | warning, info | Every design doc records its decisions |
| [`decisions-structure`](#decisions-structure) | warning | Decision docs have a title, belong to a segment and cite no specs |
| [`path-coherent-prefix`](#path-coherent-prefix) | warning | A spec file's declared prefix matches its design doc's `prefix:`, or its folder path when the design doc declares none |
| [`misplaced-ears`](#misplaced-ears) | warning | Spec lines live in spec files, not in design docs |
| [`arrow-doc-structure`](#arrow-doc-structure) | info | `## References` subsections have names the tools recognise |
| [`ears-lint`](#ears-lint) | warning | Spec lines are in an EARS form, state one obligation and avoid the project's imprecise terms |
| [`code-coverage`](#code-coverage) | warning | Every implemented `[x]` spec is cited by code |
| [`lost-links`](#lost-links) | warning | No implemented, cited spec lost its marker or its last citation since a base revision |
| [`proven-coverage`](#proven-coverage) | error, warning | Every implemented, test-cited spec has a passing test in the test run's JUnit results |

Run a subset with `lidc check --only coverage,reverse-orphan`, or pass `checks` to the `lid_check` MCP tool.

`ears-lint` and `code-coverage` are opt-in: they run only when named in `--only`, the `checks` parameter or
[`settings.checks`](project-layout.md#settings). `lost-links` runs only with `lidc check --base REV`, the `base`
parameter of `lid_check` or `settings.base`, and `proven-coverage` only with `lidc check --results GLOB`, the `results`
parameter or `settings.results`.

## What each check guards

Each check watches one part of the project. Intent flows down from `index.yaml` to the spec files, and tests and code
point back at the specs they cite.

```mermaid
flowchart TB
    subgraph IDX["index.yaml: segments and their edges"]
        direction LR
        schema:::err ~~~ dag:::err
    end
    subgraph ARW["arrow docs: each segment's references"]
        direction LR
        reference-coherence:::err ~~~ orphan:::warn ~~~ arrow-doc-structure:::info
    end
    subgraph LLD["design docs and decision docs"]
        direction LR
        lld-decisions:::warn ~~~ decisions-structure:::warn ~~~ misplaced-ears:::warn
    end
    subgraph SPC["spec files"]
        direction LR
        spec-id-format:::err ~~~ implementing-artifacts:::err ~~~ path-coherent-prefix:::warn ~~~ ears-lint:::optin
    end
    subgraph CIT["tests and code"]
        direction LR
        reverse-orphan:::err ~~~ coverage:::warn ~~~ spec-status-counts:::warn ~~~ staleness:::warn ~~~ code-coverage:::optin ~~~ lost-links:::optin ~~~ proven-coverage:::optin
    end
    IDX --> ARW --> LLD --> SPC
    CIT -- "cite with @spec" --> SPC

    classDef err stroke:#d32f2f,stroke-width:2px
    classDef warn stroke:#f59e0b,stroke-width:2px
    classDef optin stroke:#f59e0b,stroke-width:2px,stroke-dasharray:4 3
    classDef info stroke:#94a3b8,stroke-width:2px,stroke-dasharray:4 3
```

A red outline is a check whose most severe finding is an error, amber a warning, and dashed grey an info. Dashed amber marks the [opt-in checks](#opt-in-checks), which report warnings when they run.

## The segment graph

### `schema`

Every segment named in `blocks`, `blockedBy`, `children`, `parent`, `merged_into` or `taxonomy` must exist in
`arrows`, and every `detail:` path must point at an arrow doc under `docs/arrows/`. A `MERGED` segment needs a
`merged_into` (error). `merged_into` on a segment that is not `MERGED` is a warning. A missing or unknown
`status` loads as `UNMAPPED`, and a `taxonomy` cluster that is neither a list of segment names nor `standalone` is
ignored; each is reported here (error) instead of stopping the load, as are a `settings` entry
that cannot be used and a `segments:` map written in place of `arrows:`.
A symlink with a visible name that leads outside the project or to a hidden path, and an
arrow doc's `### HLD`, `### LLD` or `### EARS` reference that does, are not loaded; each is a warning here that
names the link, or the reference as written, and never what it leads to.

**Fix:** correct the segment name, path, status or cluster, or add the missing segment. For a link or reference
that was not loaded, copy the file into the project, or remove the link or reference.

#### Entries the loader repaired

Statuses are upper case, so `ok` is unknown. A `standalone` cluster is a single segment named like the cluster; one whose
name is not a valid segment ID is ignored too. An empty cluster (`core:`) is an empty list, not a finding.

A repair is reported at the line of the key in `index.yaml` (`status:`), or of the segment when the key is missing.
Repairs are `schema` findings, so a run that leaves `schema` out (`lidc check --only coverage`, or `lid_check` with
`checks` that do not name it) does not report them, though the repaired values are still used: a segment whose
status was unreadable counts as `UNMAPPED`.

A `detail:` path is resolved against `docs/arrows/` and only has to exist, so it may point into the intent tree
(`../intent/auth/auth-design.md`).

### `dag`

The `blocks` edges must not form a cycle, and a segment must not block itself. Each cycle is reported once, with the
segments in it.

**Fix:** remove one of the `blocks` edges in the cycle. Usually one of them should be a `children` relation instead.

## Links between documents

### `reference-coherence`

Every path listed under an arrow doc's `## References`, as `###` bullets (`### HLD`, `### LLD`, `### EARS`, `### Tests`,
`### Code`) or as rows of a references table, must exist. For `path.md §Section`, only the path is checked. An HLD, LLD or
EARS path that discovery refuses is not checked here, so its existence is never probed; [`schema`](#schema) reports it.

**Fix:** correct the path, or remove its bullet or table entry if the file is gone.

### `implementing-artifacts`

A spec file can list the files that implement it under `**Implementing artifacts**:`. Each of those paths must exist.

**Fix:** correct the path, or remove it from the list if the file is gone.

### `orphan`

Every design doc (`*-design.md`) and spec file (`*-specs.md`) under `docs/intent/` must be listed under some arrow
doc's `## References`. Otherwise nothing leads to it.

**Fix:** add the file to its segment's arrow doc, under `### LLD` or `### EARS`, or as an `LLD`/`EARS` row of its
references table.

#### Files that are not orphans

A file listed under `unmapped` in `index.yaml` is not reported, and neither is a design doc that a segment's `detail:`
points at.

### `arrow-doc-structure`

The tools recognise a `###` subsection under `## References` by its first word: `HLD`, `LLD`, `EARS`, `Tests` or
`Code`. A heading such as `### Tests / Evals` is fine. A heading with an unknown first word, or one that names two
sections, is reported, and its paths do not count for anything.

**Fix:** start the heading with `HLD`, `LLD`, `EARS`, `Tests` or `Code`, and split a heading that names two sections
into two.

## Spec lines

### `spec-id-format`

- **Error:** a line that looks like a spec but does not match the exact form, such as an indented line, `- [X]` or
  `**AUTH-004:**` with the colon inside the bold. Such a line is not loaded, so without this check it would silently
  vanish.
- **Error:** the same ID defined twice in the project.
- **Warning:** an ID that does not start with the `prefix:` declared at the top of its spec file.

The exact form is in [Project layout](project-layout.md).

**Fix:** rewrite the line in the exact form, give one of two specs that share an ID the next free one
(`lidc next-id`), and make the ID and the file's `prefix:` agree.

#### Other `spec-id-format` findings

- **Error:** a line in the exact form whose ID is not a valid spec ID, such as `**CORE-ABC**` with no digit in a `CORE`
  file. It is not loaded either. A label that neither ends in an all-digit segment nor starts with the file's prefix,
  such as `**TODO-NEXT**` or `**e2e-tests**`, is a task item, not a spec, and is not reported (see
  [Spec lines](project-layout.md#spec-lines)).
- **Warning:** an ID that belongs to another spec file. An ID belongs to the file whose effective prefix is the longest
  one it starts with, so `TASK-TRACKER-001` in a `TASK` file is reported when a `TASK-TRACKER` file exists. See
  [Prefix](project-layout.md#prefix).

### `path-coherent-prefix`

A spec file's declared `prefix:` should match the prefix its folder implies: `AUTH` for `docs/intent/auth/`, and
`PAYMENT-GATEWAY` for `docs/intent/payment/gateway/`.

**Fix:** change the `prefix:`, or move the file to the folder that matches it.

#### When the design doc declares a prefix

When a design doc in the same folder declares `prefix:`, as LID 1.4's template does, the spec file's `prefix:` is
compared with that instead of the folder path. A spec file without `prefix:` is not checked.

When the design docs in one folder declare different prefixes, none of them applies and the folder path's prefix is
used. That is reported once per folder as a warning at the first design doc, naming each doc and its prefix.

### `misplaced-ears`

Spec lines in a design doc (`*-design.md`) or in `docs/high-level-design.md` are reported. Spec lines are only
loaded from spec files, so these are invisible to every other check.

**Fix:** move the lines to the segment's `-specs.md` file.

## Citations

### `reverse-orphan`

Every spec ID cited from a test or code file must be defined in a spec file. Citations in other files, such as
Markdown notes, are not checked.

**Fix:** add the spec, correct the ID, or delete the citation. In your editor, the quick fix adds the ID to the spec
file that owns its prefix.

### `coverage`

Every spec marked `[x]` must be cited by at least one **test**. A citation from code alone does not count, because it
shows where a spec is implemented, not that it works.

**Fix:** cite the spec from a test that exercises it. If it is not implemented after all, mark it `[ ]`. The editor
offers that quick fix when nothing cites the spec.

### `spec-status-counts`

An open `[ ]` or deferred `[D]` spec that tests or code already cite is probably implemented, and its marker is out of
date.

**Fix:** mark it `[x]` (the editor's quick fix), or remove the citations.

### `staleness`

Runs when `docs/arrows/stamps.yaml` exists, and reports nothing otherwise. An `[x]` marker and a citing test say
nothing about whether either changed since someone judged that the test checks the spec. `lidc stamp` records, for
each spec, a hash of its text and of the block of every test that cites it, with a verdict. This check hashes them
again: a stamped `[x]` spec whose hash differs is a warning, as is a stamp whose spec is no longer defined or no longer
`[x]`. Moving or re-indenting a test block keeps its hash. A stamps file that cannot be read is an error. In the
editor, the open files are read as they are, unsaved edits included, so editing a stamped spec or a test block citing
it shows the warning at once and undoing the edit clears it.

**Fix:** review the spec and its tests, then run `lidc stamp ID` to record the new hash; remove an obsolete stamp from
the file.

## Design and decisions

### `lld-decisions`

A design doc should have a `## Decisions & Alternatives` table with at least one row (warning). A table with only
its header row, as `lidc init` scaffolds it, is an info instead, so a fresh project passes `--fail-on warning`. A
segment with a non-empty `decisions/` folder is exempt. When more than half the rows are marked `[inferred]`, an info
says so: the decisions were reconstructed from the code, not recorded when they were made.

**Fix:** add a row for each decision the design makes: what was decided, what was chosen, the alternatives and why.
Check rows marked `[inferred]` with the people who made the decisions, and drop the marker once they are confirmed.

### `decisions-structure`

A decision doc, in `docs/decisions/` or `docs/intent/<segment>/decisions/`, must have an H1 title, its folder must be a
segment that exists, and it must not cite specs with `@spec`.

**Fix:** give the doc a `# Title`, move it to `docs/decisions/` or the folder of a segment in `index.yaml`, and cite
the specs from tests or code instead.

## Opt-in checks

These checks are stricter than the methodology requires, so they never run by default. Turn them on for a project
with `settings.enable` in `index.yaml`, which adds them to the checks that run anyway, or name them in `--only`, in
the `checks` parameter of `lid_check` and `lid_fix`, or in `settings.checks`:

```yaml
settings:
  enable: [ears-lint, code-coverage]
  ears_lint:
    imprecise_terms: [fast, user-friendly, robust]
```

`settings.checks` replaces the default list, so with it, list every check you want to keep.

### `ears-lint`

Opt-in: it runs only when named in `settings.enable`, `settings.checks`, `--only` or the `checks` parameter of `lid_check`. Each
spec line, ignoring a trailing marker such as `(eval)` or `*(eval)*`, is checked three ways:

- **EARS form:** the text starts with `The`, `When`, `While`, `Where` or `If` and contains `shall`, both in any case
  (`SHALL` counts), as in `When …, the system shall …`. Clauses can be chained: `While …, when …, the system shall …`.
- **One obligation:** `shall` appears once, in any case. A line with two states two requirements.
- **Imprecise terms:** no term listed in `settings.ears_lint.imprecise_terms` appears in the text, matched as a whole
  word or phrase, ignoring case. There is no default list.

**Fix:** rewrite the line in an EARS form, split it into one spec per `shall`, or replace the term with a condition a
test can check.

### `code-coverage`

Opt-in: it runs only when named in `settings.enable`, `settings.checks`, `--only` or the `checks` parameter of `lid_check`. Every
spec marked `[x]` must be cited by at least one **code** file. A citation from a test alone does not count, because it
shows that a spec works, not where it is implemented. Together with `coverage`, it requires both.

**Fix:** cite the spec with `@spec` from the code that implements it. If it is not implemented after all, mark it
`[ ]`.

## Comparing with a base revision

A downgraded spec is reported at its spec line. A deleted one is reported at the spec file that defined it, with no
line. See [Guarding against lost links](cli.md#guarding-against-lost-links).

### `lost-links`

Runs only with `lidc check --base REV`, the `base` parameter of `lid_check` or
`settings.base`, which compare the project with the same project at a git revision. A spec that was marked `[x]` and cited by a test or code at the base is reported
when nothing cites it now and either it is now `[ ]` or `[D]`, or no spec file defines it any more. Every other check
accepts both changes, so without this one a lost link goes unnoticed. LID allows removing specs that are no longer
wanted, so these are warnings.

**Fix:** restore the `[x]` marker or the spec, and a citation, if the behaviour is still wanted. Otherwise accept the
removal, or record the warning in a baseline.

## Checking test results

A failing or unproven spec is reported at its spec line. See [Proving coverage with test results](cli.md#proving-coverage-with-test-results).

### `proven-coverage`

Runs only with `lidc check --results GLOB`, the `results` parameter of `lid_check` or
`settings.results`, which read the JUnit XML reports a test run wrote. `coverage` accepts a spec once a test file cites it, though that test may be skipped,
never run, or failing. This check joins each `[x]` spec's test citations to the test cases reported for those files:
a case whose `file` attribute is the cited file's path, or a `/`-bounded suffix of it, or, without a `file`, whose
`classname`, split at `.`, `::` and `$`, has leading parts that read as a path end the path without its extension
(so a nested class or a pytest test class still names its file), or is a cargo-nextest binary ID `CRATE::BIN` for a
path ending `CRATE/tests/BIN.rs`. Within a file, each citation is joined
to its own test where it can be: the test named on the citation's line or on the first line under it past attributes
and decorators (`fn`, `def`, `func`, `fun` or `void` NAME, or `it("…")` / `test("…")`); citations stacked on
consecutive comment lines share the test under the last. Its cases are those whose `name` is NAME, ends with it after `::`,
`.`, `/` or a space, or adds parameters (`NAME[1]`, `NAME()`, `NAME/sub`), keeping the shortest such names and any longer one under another group's prefix (`admin saves` beside `user saves`). When the
line is a group (`describe(`, `mod`, `class`) or no case names the test, every case of the file counts, and a failure
says "matched by file". A failing case is an error. No matching
case, or only skipped ones, is a warning. A passing case and no failing one proves the spec. Specs no test cites are
left to `coverage`.

**Fix:** fix the failing test or the code it exercises; for a warning, make sure the citing tests run and that their
report is among the results.
