# lidc CLI

`lidc` is the command-line checker for LID projects. It scaffolds a project, runs the coherence checks, and prints status and decision summaries. Use it locally and as a gate in CI. To install it, see [Installation](installation.md).

## Synopsis

```text
lidc [--root <PATH>] [--json] <COMMAND> [OPTIONS]
```

| Flag | Meaning |
|---|---|
| `--root <PATH>` | Where discovery starts. Defaults to the current directory. `lidc` walks upward to the nearest `docs/arrows/index.yaml`. For `init`, it is the directory to scaffold into. |
| `--json` | Print JSON instead of text, from every command, with the field names of the matching MCP tool: `init` prints `{root, segment, files_created, files_kept}`. An error is printed to stdout as `{"error": {"message": …}}`, still with exit code 2. |
| `--version`, `-V` | Print the version. |
| `--help`, `-h` | Print help, for `lidc` or for one subcommand (`lidc check --help`). |

`--root` and `--json` are global: they can come before or after the subcommand, so `lidc --json check` and `lidc check --json` are the same.

`lidc` reads no environment variables.

## lidc init

Scaffolds a new LID project.

```sh
lidc init [--segment NAME] [--spec-prefix PREFIX]
```

| Flag | Default | Meaning |
|---|---|---|
| `--segment NAME` | `core` | Name of the first segment. |
| `--spec-prefix PREFIX` | the segment name, uppercased | Spec-ID prefix written to the spec file's `prefix:` frontmatter. |

It creates:

- `docs/arrows/index.yaml` with `schema_version: 2` and the segment at `status: UNMAPPED`, `detail: <segment>/overview.md`;
- `docs/arrows/<segment>/overview.md`, an arrow doc whose `## References` lists the two intent files;
- `docs/intent/<segment>/<segment>-specs.md` with `prefix:` frontmatter;
- `docs/intent/<segment>/<segment>-design.md`, with an empty `## Decisions & Alternatives` table. Until you add a row, `lidc check` reports it as an `lld-decisions` info, so a fresh project passes `--fail-on warning`;
- `AGENTS.md` with the LID instruction block (LID 1.4.7), and `CLAUDE.md`. On Unix `CLAUDE.md` is a symlink to `AGENTS.md`; elsewhere it is a one-line file containing `@AGENTS.md`. Either file is left alone if it already exists; the summary then says whether `AGENTS.md` already has the LID block (a `## LID` or `## Linked-Intent Development` heading) or the block was not added, in which case copy it in by hand.

`init` fails if `docs/arrows/index.yaml` already exists. Any of the other files that already exist are left as they are, and the summary lists them under **Kept (already existed)** instead of **Created**. Before writing anything, it checks that the segment name is lowercase kebab-case (`core`, `payment-gateway`) and that the prefix is upper-case groups (`AUTH`, `PAYMENT-GATEWAY`); either one wrong is an error (exit 2).

```text
$ lidc init --segment auth
Initialized LID project at /home/me/shop

Created:
  docs/arrows/index.yaml               schema v2, segment 'auth'
  docs/arrows/auth/overview.md         stub arrow document
  docs/intent/auth/auth-specs.md
  docs/intent/auth/auth-design.md
  AGENTS.md                            LID v1.4.7 instruction file
  CLAUDE.md                            symlink → AGENTS.md

Next:
  edit AGENTS.md                    add project context above the LID block
  lidc check                        verify coherence
  lidc status                       segment and spec summary
```

The file formats are described in [Project layout](project-layout.md).

## lidc check

Runs the coherence checks and reports what it finds.

```sh
lidc check [--only ID,ID,...] [--fail-on error|warning|info] [--baseline FILE | --no-baseline | --write-baseline FILE] [--base REV | --no-base] [--results GLOB... | --no-results]
```

| Flag | Default | Meaning |
|---|---|---|
| `--only` | `settings.checks`, else all checks except the opt-in ones | Comma-separated check IDs to run. An unknown ID is an error (exit 2). Leaving out `schema` also leaves out the reports of [`index.yaml` entries the loader repaired](checks.md#entries-the-loader-repaired). |
| `--fail-on` | `settings.fail_on`, else `error` | Lowest severity that makes the run fail (exit 1). |
| `--baseline FILE` | `settings.baseline` | Report, and fail on, only findings the baseline file does not record. See [Baselines](#baselines). `FILE` is relative to the working directory; `settings.baseline` to the project root. |
| `--no-baseline` | | Ignore `settings.baseline` and report every finding. |
| `--write-baseline FILE` | none | Record the current findings (after `--only`) in `FILE`, replacing it, and exit 0. |
| `--base REV` | `settings.base` | Also compare with the project at git revision `REV` and report [lost links](#guarding-against-lost-links) as `lost-links` warnings. |
| `--no-base` | | Ignore `settings.base`. |
| `--results GLOB` | `settings.results` | Read JUnit XML test results (a path, or a glob with `*` and `**`, relative to the working directory; repeatable) and report [unproven coverage](#proving-coverage-with-test-results) as `proven-coverage` findings. `settings.results` patterns are relative to the project root. |
| `--no-results` | | Ignore `settings.results`. |

15 of the 19 checks run by default, in a fixed order. [Checks](checks.md) describes each one and its severity. The IDs accepted by `--only` are:

`schema`, `arrow-doc-structure`, `reference-coherence`, `orphan`, `reverse-orphan`, `spec-id-format`, `coverage`, `spec-status-counts`, `lld-decisions`, `dag`, `implementing-artifacts`, `decisions-structure`, `path-coherent-prefix`, `misplaced-ears`, `ears-lint`, `code-coverage`, `lost-links`, `proven-coverage`, `staleness`

`ears-lint` and `code-coverage` are [opt-in](checks.md#opt-in-checks): they run only when named in `--only`, `settings.checks` or `settings.enable`. [`lost-links`](checks.md#lost-links) reports only with `--base` or [`settings.base`](project-layout.md#settings), and [`proven-coverage`](checks.md#proven-coverage) only with `--results` or `settings.results`; an `--only` that leaves either check out also turns its setting off. Naming either check in `--only`, `settings.checks` or `settings.enable` without its input prints a warning on stderr, since it would report nothing. [`staleness`](checks.md#staleness) runs by default but reports nothing until [`lidc stamp`](#lidc-stamp) has written a stamps file.

Text output groups findings by severity, errors first. Each finding shows the location, the check ID, the message and, after `→`, a suggested fix:

```text
$ lidc check
ERRORS (1)
  src/auth.rs:3  [reverse-orphan]
    `AUTH-009` is cited here but is not defined in any spec file
    → either add `AUTH-009` to a spec file, delete the citation, or alias it to an existing spec

WARNINGS (1)
  docs/intent/auth/auth-specs.md:8  [coverage]
    spec `AUTH-002` is marked [x] (implemented) but no test file cites it
    → cite `AUTH-002` from a test that exercises this requirement: `@spec AUTH-002` in a comment, or `spec_ids` in an eval JSON file

2 finding(s)
```

A clean run prints `no findings`. Colour is used only when stdout is a terminal.

With the default `--fail-on error`, warnings and infos are reported but the exit code stays 0. Use `--fail-on warning` to fail on warnings too, or `--fail-on info` to fail on anything.

### JSON output

`lidc check --json` prints one JSON document:

```json
{
  "tool": { "name": "lid-cli", "version": "0.5.0" },
  "summary": {
    "findings": 2,
    "by_severity": { "error": 1, "warning": 1 },
    "by_check": { "coverage": 1, "reverse-orphan": 1 }
  },
  "findings": [
    {
      "id": "3f6c2a91d04b7e58",
      "check": "reverse-orphan",
      "severity": "error",
      "category": "orphans",
      "message": "`AUTH-009` is cited here but is not defined in any spec file",
      "location": { "path": "src/auth.rs", "line": 3 },
      "spec": "AUTH-009",
      "remediation": "either add `AUTH-009` to a spec file, delete the citation, or alias it to an existing spec"
    }
  ]
}
```

| Field | Meaning |
|---|---|
| `tool` | `name` is the package name, `lid-cli`; `version` is the `lidc` version. |
| `summary.findings` | Number of findings. |
| `summary.by_severity`, `summary.by_check` | Counts per severity and per check ID. Keys with no findings are left out. |
| `findings[].id` | A stable ID for the finding, 16 hex digits: a hash of what a [baseline](#baselines) matches it on (check, path, spec, and the message without line numbers when there is no spec). It stays the same when the finding moves to another line or the project to another directory, and `lid_check` gives the same finding the same ID. The second and later copies of a finding (the same spec cited twice in one file, say) get `-2`, `-3`, … in line order, so IDs are unique within a report. The copies are numbered over every finding, before a baseline sets any aside, so a finding has the same ID with or without `--baseline`: when a baseline sets a copy aside, the copies left keep their suffixes, and a report can hold `<id>-2` without `<id>`. The suffix is positional: it shifts when a copy is added or removed above it. |
| `findings[].check` | Check ID. |
| `findings[].severity` | `error`, `warning` or `info`. |
| `findings[].category` | `schema`, `references`, `coverage`, `staleness`, `dag`, `lint` or `orphans`. |
| `findings[].message` | What is wrong. |
| `findings[].location` | Optional. `path` is relative to the project root and `/`-separated on every OS (a file outside the root, such as a `--results` file, keeps its own path); `line` is present when the finding has one. `related` paths are the same; paths in `message` lose the root prefix and are `/`-separated too. |
| `findings[].spec` | Optional. The spec ID involved. |
| `findings[].remediation` | Optional. Suggested fix. |
| `findings[].related` | Optional. Other locations the finding involves, such as the first definition of a duplicated spec ID, each `{path, line?}`. Left out when empty. |

With `--baseline`, `findings` and `summary` cover only the new findings, and a `baseline` object says what was set aside: `{"path": …, "baselined": 12, "resolved": 1}`. `baselined` counts the findings the file covered; `resolved` counts recorded findings that no longer occur, among the checks this run looked for: with `--only`, or when neither `--base` / `settings.base` nor `--results` / `settings.results` applies, the entries of the other checks (lost-links, proven-coverage) are neither matched nor counted. `--write-baseline` prints `{"baseline": {"path": …, "findings": 13}}`.

Text and JSON are the only output formats.

### Baselines

A project that adopts `lidc` with many existing findings can accept them for now and gate only on new ones:

```sh
lidc check --write-baseline lid-baseline.json   # record today's findings; commit the file
lidc check --baseline lid-baseline.json         # report and fail only on findings it does not record
```

A finding is matched by its check, its file (relative to the project root) and its spec ID, so a finding that only moves within its file, or whose message a later release rewords, stays baselined. A finding with no spec ID, or from `ears-lint` (which can report several problems with one spec), is matched by its message too, with line numbers removed, so rewording it makes it new; the file records every message for people to read. Each entry has a count, so a second copy of a recorded finding is new. When the report says recorded findings no longer occur, run `--write-baseline` again to shrink the file. Any file name works; a name that does not start with `.` can also be passed to `lid_check` (whose file tools refuse hidden files).

The file is JSON, version 1:

```json
{
  "version": 1,
  "findings": [
    { "check": "reverse-orphan", "path": "src/auth.rs", "spec": "AUTH-009",
      "message": "`AUTH-009` is cited here but is not defined in any spec file", "count": 1 }
  ]
}
```

A file that cannot be read or parsed, or has another `version`, is an error (exit 2).

### Guarding against lost links

Flipping a spec from `[x]` to `[ ]`, or deleting it together with its citations, leaves a project every check accepts.
`--base` compares the project with the same project at a git revision, such as the branch a pull request targets:

```sh
lidc check --base origin/main --fail-on warning
```

Each spec that was `[x]` and cited by a test or code at `REV`, and that nothing cites now, is reported as a
[`lost-links`](checks.md#lost-links) warning when it is now `[ ]` or `[D]` (at its spec line) or no longer defined (at
the spec file that defined it). A spec that is still `[x]`, or still cited, is not reported. LID allows deleting specs
that are no longer wanted, so these are warnings: they fail the run only with `--fail-on warning`, and a baseline can
record the ones you accept. They are added to the checks `--only` selects.

The files are read from the revision's tree as committed (`export-ignore` and `export-subst` attributes do not apply),
so the repository, its index and its worktrees are not changed. The project may sit in a subdirectory of the
repository. A revision that does not name a commit, a project outside a git repository, or a revision without the
project is an error (exit 2).

### Proving coverage with test results

`coverage` accepts a spec once a test file cites it, even when that test is skipped, never runs, or fails. `--results`
reads the JUnit XML reports your test runner wrote and checks each `[x]` spec against them:

```sh
pytest --junitxml=reports/unit.xml
lidc check --results 'reports/**/*.xml'
```

A test case belongs to a cited test file when its `file` attribute is the file's path (or a `/`-bounded suffix of it),
or, when it has no `file` (or an empty one), when its `classname` split at `.`, `::` and `$` has leading parts that,
read as a path, end the file's path without its extension. So surefire's `com.example.AuthTest` and
`com.example.AuthTest$Inner` both belong to `src/test/java/com/example/AuthTest.java`, and pytest's
`tests.test_auth.TestLogin` to `tests/test_auth.py` (pytest's default `junit_family=xunit2` writes no `file`; pass
`-o junit_family=xunit1` if you want it). A cargo-nextest binary ID `CRATE::BIN` also matches `CRATE/tests/BIN.rs`,
so `lid-cli::check` reports on `crates/lid-cli/tests/check.rs`; that needs the crate's directory to be named like the
crate, and unit tests inside `src/` are not matched. Symbolic links in a glob are followed, and a directory it cannot read is an
error. For each `[x]` spec
a test cites, a failing case in one of its test files is a [`proven-coverage`](checks.md#proven-coverage) error; no
matching case, or only skipped ones, is a warning; a passing case proves it. The findings are added to the checks
`--only` selects and go through baselines and `--fail-on` like any other. Quote a glob so the shell does not expand it.
A glob searches hidden and ignored directories, where build output usually lives, but not `.git` or `node_modules`
unless it names them (`'web/node_modules/**/*.xml'`). A pattern that matches no file, or a file that is not JUnit XML, is an error (exit 2).

## lidc status

Prints a summary of the project.

```sh
lidc status
```

```text
$ lidc status
LID repo: /home/me/shop   schema v2

Segments   3 total
  MAPPED       1
  OK           1
  PARTIAL      1

Specs      12 total
  [x] 8 implemented   [ ] 3 open   [D] 1 deferred   (66 % covered)

Drift       1 segment has drift notes
Next        2 segments have active next-work entries

Run `lidc check` for full coherence findings.
```

`% covered` is implemented specs over all specs. The drift and next counts are the segments with a `drift` or `next` field in `index.yaml`.

`lidc status --json` prints the same data:

```json
{
  "root": "/home/me/shop",
  "schema_version": 2,
  "segments": { "total": 3, "by_status": { "MAPPED": 1, "OK": 1, "PARTIAL": 1 } },
  "specs": { "total": 12, "implemented": 8, "open": 3, "deferred": 1 },
  "drift_count": 1,
  "next_count": 2
}
```

`status` exits 0 whenever the project loads.

## lidc decisions

Lists decision documents: project-level ones in `docs/decisions/` and per-node ones in `docs/intent/<node>/decisions/`.

```sh
lidc decisions [--scope project|node]
```

| Flag | Default | Meaning |
|---|---|---|
| `--scope` | both | `project` for `docs/decisions/` only, `node` for per-node decisions only. Any other value is an error (exit 2). |

```text
$ lidc decisions
Decision documents   2 total

Project  (docs/decisions/)
  docs/decisions/0001-postgres.md                   Use PostgreSQL for all persistent state

auth
  docs/intent/auth/decisions/0001-server-sessions.md  Store sessions server-side
```

Project-level documents come first, then per-node documents grouped by segment. The title is the document's H1.

`lidc decisions --json` prints an array of `{path, scope, title, segment}` objects. `scope` is `project` or `node`; `segment` is present only for node decisions; `path` is relative to the project root and `/`-separated.

```json
[
  {
    "path": "docs/intent/auth/decisions/0001-server-sessions.md",
    "scope": "node",
    "segment": "auth",
    "title": "Store sessions server-side"
  }
]
```

## lidc specs

```text
lidc specs [ID…] [--segment S] [--prefix P] [--status open|implemented|deferred] [--no-text]
```

Lists spec lines with their file and line. Every filter given must match; with none, every spec is listed in file order.

| Option | Meaning |
|---|---|
| `ID…` | Only these IDs. Each must be defined somewhere; an undefined ID is an error (exit 2). |
| `--segment S` | Only the specs in the segment's `<S>-specs.md`. An unknown segment, or one with no specs file, is an error. |
| `--prefix P` | Only IDs whose whole prefix is `P`: `TASK` matches `TASK-001`, not `TASK-TRACKER-001`. |
| `--status` | Only specs with this status. Any other value is an error. |
| `--no-text` | Leave out each spec's text. |

Text output is one row per spec, `ID  status  file:line  text`, with the text cut to the terminal width (`COLUMNS`, default 120). `--json` prints an array of `{id, status, file, line, prefix?, text?}`, the entries of the `lid_list_specs` MCP tool, with `file` relative to the root. An empty result is success.

## lidc next-id

```text
lidc next-id <segment>
```

Prints the ID `lid_add_spec` would assign next in the segment, for example `TASK-004`, and nothing else, so it can be captured in a shell variable. It is one past the highest number of the specs file's prefix used anywhere in the project, and never below the file's `next:` frontmatter. No file is changed. `--json` prints `{spec_id, file}`. An unknown segment, a segment with no specs file, one with no usable prefix, or a `next:` that is not a whole number is an error.

## lidc refs

```text
lidc refs <ID>… [--kind code|test|spec|other]
```

Lists every citation of the given spec IDs: `@spec` comments and JSON `spec_ids` entries, with the same exclusions as `lidc check` (string literals, nested LID projects, ignored files). IDs are case-insensitive. Text output groups the citations by ID as `kind  file:line`. `--json` prints an array with one `{id, defined, citations}` object per ID given, each citation `{file, line, kind}`; it is the result of the `lid_find_spec_references` MCP tool for that ID. `defined` is `false` for an ID that no spec file defines; those of its citations with kind `code` or `test` are exactly what `reverse-orphan` reports. An undefined ID and a defined one nothing cites (`citations: []`) are told apart. A string that is not a valid spec ID is an error.

## lidc explain

```text
lidc explain [<check>]
```

With no argument, lists every check with its severity and a one-line summary. With a check ID, prints what the check guards and how to fix its findings: the text of its section on the [Checks](checks.md) page. `--json` prints `[{id, severity, summary}]` or `{id, severity, summary, details}`. An unknown check is an error, and the message lists the valid IDs. It needs no LID project. The same explanation is served by `lid-mcp` as the resources `lid://checks/<id>`.

## lidc impact

```text
lidc impact <file>… [--transitive]
git diff --name-only main | lidc impact -
```

Maps changed files to what they touch. Paths may be root-relative or absolute; `-` reads one path per line from stdin.

- A code or test file touches the spec IDs it cites.
- A specs file touches the specs it defines and its segment (in a schema-1 project, every segment whose arrow doc lists it).
- A design doc or arrow doc touches its segment (for a design doc in a schema-1 project, every segment whose arrow doc lists it).
- A spec touches the segments whose specs file defines it.
- The dependents are the segments reached from those through `blocks` and `children`, and the segments that list them in `blockedBy`: one hop, or every hop with `--transitive`.

`--json` prints `{files: [{path, specs, segments}], specs, segments, dependents, unmapped}`, the same document as the `lid_impact` MCP tool. Files that map to nothing are listed under `unmapped`, never dropped. Any result is success.

## lidc fix

```text
lidc fix [--only ID,ID,...] [--apply]
```

Lists the spec-marker changes that resolve current findings, the quick fixes `lid-lsp` offers, and with `--apply` writes them:

- `spec-status-counts`: an open (`[ ]`) or deferred (`[D]`) spec cited from code or tests is marked implemented (`[x]`).
- `coverage`: an implemented spec that nothing cites, not even code, is marked open. A spec cited only from code keeps its `[x]`: marking it open would only trade one finding for another.

Without `--only` the fixes cover the project's `settings.checks` (see [Settings](project-layout.md#settings)). Without `--apply` no file is changed. Both checks call their findings a judgement (was the work really done, or is the citation stale?), so review the list before applying it. `--only` limits the fixes to some checks. A spec ID defined more than once gets no fix, and neither does an undefined citation (`reverse-orphan`), whose fix is a requirement to write or a typo to correct.

Text output is one row per fix, `file:line  Mark AUTH-001 implemented  (check)`. `--json` prints `{applied, fixes}`, each fix `{check, spec, path, line, from, to, title}` with `path` relative to the root, the result of the `lid_fix` MCP tool. The exit code is 0 whether or not there are fixes. Each fix is written to its specs file atomically, one after another; if one cannot be written, `--apply` stops there and exits 2 with an error naming that fix and the fixes already written, which stay written.

## lidc stamp

```text
lidc stamp [ID...] [--verdict TEXT]
```

Records that implemented specs were reviewed against the tests that cite them, for the [`staleness`](checks.md#staleness) check. For each spec it writes, to [`docs/arrows/stamps.yaml`](project-layout.md#stamps), a hash of the spec's text and of the block of every test citing it, with a verdict. When the spec or one of those test blocks changes, `lidc check` reports a `staleness` warning until someone reviews it and stamps it again.

| Option | Default | Meaning |
|---|---|---|
| `ID…` | every implemented spec a test cites | The specs to stamp. Each must be defined and implemented (`[x]`); any other ID is an error (exit 2) and nothing is written. |
| `--verdict TEXT` | `ok` | The verdict to record, a free string such as `ok` or `reviewed by alice`. |

Entries for other specs are kept, so `lidc stamp AUTH-002` re-stamps one spec only. The file is written atomically, and only if it still holds what was read: when it changed meanwhile, say by another `lidc stamp`, the command fails (exit 2) without writing, rather than drop the other run's stamps, and can simply be run again. Text output is one row per spec, `ID  HASH  VERDICT`, then a count. `--json` prints `{path, stamped}`, each entry `{id, hash, verdict}`, the result of the `lid_stamp` MCP tool. A stamps file that cannot be parsed is an error (exit 2) and is not overwritten.

```text
$ lidc stamp AUTH-002 --verdict reviewed
AUTH-002  9c1e0b5f3a7d2e48  reviewed
stamped 1 specs in docs/arrows/stamps.yaml
```

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Success. For `check`, no finding at or above `--fail-on`. For the query commands (`specs`, `next-id`, `refs`, `explain`, `impact`), `fix` and `stamp`, any result, including an empty one. |
| `1` | `check` found at least one finding at or above `--fail-on`. |
| `2` | The command could not run. See below. |

Exit 2 covers:

- no `docs/arrows/index.yaml` at or above `--root`;
- a `schema_version` other than `1` or `2`;
- a file that cannot be read, or invalid YAML;
- an `index.yaml` with the wrong shape, such as `arrows` that is not a map, or a segment ID that is not lowercase kebab-case. The error names the line and, for the common shapes (`arrows` as a list, no `schema_version`, an invalid segment ID, a segment without `detail`), says what LID expects ([Load errors](project-layout.md#load-errors-and-repairs));
- an invalid `--only`, `--fail-on` or `--scope` value, or an unknown flag;
- a `--baseline` file that cannot be read or is not a version 1 baseline;
- a `--base` revision (or `settings.base`) that does not name a commit or has no LID project at the same path, a project outside a git repository, or `git` not on PATH;
- a `--results` pattern (or `settings.results` entry) that matches no file, or a results file that cannot be read or holds no JUnit test case;
- for the query commands, an unknown segment, check or status, an invalid spec ID, or an undefined ID given to `specs`;
- for `stamp`, an invalid spec ID, an ID that is not defined or not implemented, or a `docs/arrows/stamps.yaml` that cannot be parsed or has another `version`;
- `init` in a directory that already has a LID project, or with an invalid `--segment` or `--spec-prefix`.

The error is printed to stderr as `error: …` (with `--json`, to stdout as `{"error": {"message": …}}`).

A bad value in `index.yaml` does not stop the load. An unknown or missing segment `status` is read as `UNMAPPED`, and a taxonomy cluster that is not a list of segment IDs (or `standalone`) is ignored; `lidc check` reports each as a `schema` error, so it exits 1, and the other commands run on the repaired index.

## Using lidc in CI

Install `lidc` on the runner and run `lidc check`. The job fails when a check reports an error.

```yaml
name: LID

on:
  push:
    branches: [main]
  pull_request:

jobs:
  lid:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v6
      - name: Install lidc
        run: |
          curl -fsSL https://raw.githubusercontent.com/EtaCassiopeia/lid-tooling/main/install.sh \
            | bash -s -- --version v0.5.0 --dir "$HOME/.local/bin"
          echo "$HOME/.local/bin" >> "$GITHUB_PATH"
      - name: Check LID coherence
        run: lidc check
```

`install.sh` creates the `--dir` directory if needed and installs `lidc` only, unless you also pass `--mcp` or `--lsp`. Pinning `--version` keeps CI from changing under you; without it the script asks the GitHub API for the latest release. See [Installation](installation.md) for the other options.

To make warnings fail the build as well, for example an `[x]` spec that no test cites, use:

```sh
lidc check --fail-on warning
```

To turn the gate on in a project that already has findings, commit a baseline and gate on new findings only (see [Baselines](#baselines)). Naming it in `settings.baseline` makes the editors set the same findings aside:

```sh
lidc check --fail-on warning --baseline lid-baseline.json
```

To keep the findings as a build artifact, write the JSON report to a file and upload it:

```sh
lidc check --json > lid-report.json
```
