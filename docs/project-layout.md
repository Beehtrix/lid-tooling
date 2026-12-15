# Project layout

This page is the reference for the files a LID project keeps on disk (schema version 2): the arrow index, arrow docs, spec files, citations in code and tests, and decision docs. Every LID tool reads the same format. For why the files are arranged this way, see [How LID fits together](concepts.md); for what each check enforces, see [Checks](checks.md).

## Directory structure

```text
<project root>/
├── docs/
│   ├── high-level-design.md          # root HLD (optional)
│   ├── arrows/
│   │   ├── index.yaml                # segment graph: statuses, links, taxonomy
│   │   ├── stamps.yaml               # reviewed-spec hashes (optional, lidc stamp)
│   │   └── <segment>/
│   │       └── overview.md           # arrow doc: any *.md under docs/arrows/
│   ├── decisions/
│   │   └── 0001-<title>.md           # project-level decision docs
│   └── intent/
│       ├── <segment>/
│       │   ├── <segment>-specs.md    # spec lines
│       │   ├── <segment>-design.md   # LLD (low-level design)
│       │   └── decisions/
│       │       └── <title>.md        # decision docs for this node
│       └── <parent>/
│           └── <child>/              # nested segment
│               ├── <child>-specs.md
│               └── <child>-design.md
├── src/ …                            # code that cites specs
└── tests/ …                          # tests that cite specs
```

The tools find files by name and location:

| Kind | Where |
|---|---|
| Arrow index | `docs/arrows/index.yaml` |
| Stamps | `docs/arrows/stamps.yaml` (optional; see [Stamps](#stamps)) |
| Arrow docs | Every `*.md` under `docs/arrows/`, at any depth |
| Spec files | Every `*-specs.md` under `docs/intent/`, at any depth |
| LLDs | Every `*-design.md` under `docs/intent/`, at any depth |
| Root HLD | `docs/high-level-design.md` |
| Decision docs | `docs/decisions/*.md` (project) and `docs/intent/**/decisions/*.md` (node) |
| Citations | Any file in the project, subject to the [ignore rules](#ignore-rules) |

`README.md` (in any case) and files whose name starts with `_` are skipped everywhere, so a folder can carry notes that are not LID artifacts.

A file or directory is loaded only when its resolved path is inside the project and no part of it below the project root is hidden (starts with `.`). A `..` reference in an arrow doc, or a symlink that leads out of the project or to a hidden file, is skipped. A visible symlink of that kind that could be an artifact (a `.md` file or a folder), and an `### HLD`, `### LLD` or `### EARS` reference that leaves the project, names a hidden path or passes through such a link, are each reported as a [`schema`](checks.md#schema) warning that names only the link or the reference, never its target, and reads the same whether or not the target exists. A hidden file or directory is skipped without a word.

`lidc`, `lid-lsp` and `lid-mcp` find the project by walking upward from the starting directory to the nearest `docs/arrows/index.yaml`.

## How the files link

```mermaid
flowchart LR
    idx["index.yaml<br/>segment"] -- "detail:" --> arrow["arrow doc<br/>docs/arrows/…"]
    arrow -- "### HLD" --> hld["high-level-design.md"]
    arrow -- "### LLD" --> lld["segment-design.md"]
    arrow -- "### EARS" --> specs["segment-specs.md"]
    arrow -- "### Tests / ### Code" --> paths["test and code paths"]
    specs -- "**LLD**:" --> lld
    specs --> id(["spec ID<br/>AUTH-001"])
    test["test file"] -- "@spec / spec_ids" --> id
    code["code file"] -- "@spec" --> id
```

`index.yaml` names each segment and points at its arrow doc. The arrow doc's `## References` lists the design docs, spec files, tests and code for the segment. Spec files define the IDs, and tests and code cite them.

## index.yaml

A minimal index:

```yaml
schema_version: 2
arrows:
  auth:
    status: MAPPED
    detail: auth/overview.md
```

### Top-level fields

| Field | Required | Type | Meaning |
|---|---|---|---|
| `schema_version` | yes | integer | `2`, or `1` for a project in LID 1.0/1.1's flat layout (see [Schema 1 projects](#schema-1-projects)). Any other value stops every tool with an error. |
| `last_updated` | no | date (`YYYY-MM-DD`) | When the index was last reviewed. |
| `taxonomy` | no | map of cluster name to segment list, or `standalone` | Groups segments into named clusters. Every listed segment must exist. `<cluster>: standalone` is a cluster of one segment, the one named like the cluster. See [Load errors and repairs](#load-errors-and-repairs). |
| `arrows` | no | map of segment ID to segment | The segments. An index without it has none. |
| `unmapped` | no | `{docs: {intent: [path]}}` | Intent files that exist but are not yet attached to a segment, so `orphan` does not report them. Paths are relative to the project root. `unmapped.docs.llds` and `unmapped.docs.specs` are accepted for older projects. |
| `settings` | no | map | Project defaults that `lidc`, `lid-mcp` and the editors all read: `checks`, `fail_on`, `baseline`, `ears_lint`. See [Settings](#settings). |

### Segment fields

| Field | Required | Type | Meaning |
|---|---|---|---|
| `status` | yes | status | One of the nine [statuses](#segment-statuses). A missing or unknown status is read as `UNMAPPED` and reported by `schema`. |
| `detail` | yes | path | The segment's arrow doc, relative to `docs/arrows/`. It may instead point at the segment's design doc through the intent tree (`../intent/auth/auth-design.md`); that design doc is then not an orphan. `schema` reports a path that does not exist. |
| `parent` | no | segment ID | The segment this one sits under. |
| `children` | no | segment IDs | Segments under this one. |
| `blocks` | no | segment IDs | Segments that depend on this one. Must not form a cycle. |
| `blockedBy` | no | segment IDs | Segments this one depends on. |
| `merged_into` | no | segment ID | Where a `MERGED` segment went. Required when the status is `MERGED`. |
| `next` | no | string | The next piece of work. Counted by `lidc status`. |
| `drift` | no | string | Known differences between intent and code. Counted by `lidc status`. |
| `sampled` | no | date | When the segment was last sampled. |
| `audited` | no | date | When the segment was last audited. |
| `audited_sha` | no | git SHA (7 to 40 lowercase hex) | The commit the audit looked at. |

Every segment ID used in `parent`, `children`, `blocks`, `blockedBy`, `merged_into` or `taxonomy` must name a segment in `arrows`.

### Segment IDs

A segment ID is lowercase kebab-case: it starts with a letter, contains only `a-z`, `0-9` and `-`, and does not end with `-` (`^[a-z](?:[a-z0-9-]*[a-z0-9])?$`). `auth`, `payment-gateway` and `v2-api` are valid; `Auth`, `2fa` and `auth-` are not.

### Load errors and repairs

The tools refuse the whole index, with an error that names the line, when it is not valid YAML or does not have the
shape on this page: a field of the wrong type, an invalid segment ID (as a key under `arrows` or in `parent`,
`children`, `blocks`, `blockedBy` or `merged_into`), a segment without `detail`, a date that is not `YYYY-MM-DD`, a
malformed `audited_sha`, or no `schema_version`. For the shapes other tools write, the error also says what LID
expects: `arrows` as a list of `- id:` entries instead of a map keyed by segment ID, no `schema_version` (and
`segments:` in place of `arrows:`), an upper-case or otherwise invalid segment ID, or a segment without `detail`.

Some entries are repaired instead, so the rest of the project still loads, and each repair is a `schema` error:

- a segment with no `status`, or a status that is not one of the nine below, is read as `UNMAPPED`;
- a taxonomy cluster whose value is neither a list of segment IDs nor `standalone` is dropped, and so is a
  `standalone` cluster whose name is not a valid segment ID. An empty cluster (`core:`) is an empty list;
- a `segments:` map in place of `arrows:`, or beside an empty `arrows:` (with `schema_version` set), is ignored,
  so the project loads with no segments.

### Settings

```yaml
settings:
  checks: [reverse-orphan, coverage, spec-id-format]  # the checks to run when none are asked for
  enable: [ears-lint]                                 # added to those (or to the default set)
  fail_on: warning                                    # lidc check's --fail-on when it is not given
  baseline: lid-baseline.json                         # findings it records are set aside
  results: [target/test-results/**/*.xml]             # JUnit results, for proven-coverage
  base: main                                          # git revision, for lost-links
  ears_lint:
    imprecise_terms: [fast, user-friendly]            # terms the opt-in ears-lint check reports
```

Every front end reads the same block, so the editor's diagnostics and status count, `lidc check` in CI and an agent's `lid_check` agree on what is checked:

| Key | Read by | Overridden by |
|---|---|---|
| `checks` | `lidc check`, `lidc fix`, `lid_check`, `lid_fix`, `lid-lsp` | `--only`, the `checks` parameter |
| `enable` | the same | `--only`, the `checks` parameter |
| `fail_on` | `lidc check` | `--fail-on` |
| `baseline` | `lidc check`, `lid_check`, `lid-lsp` | `--baseline FILE` or `--no-baseline`; `lid_check`'s `baseline` (`""` for none) |
| `results` | `lidc check`, `lid_check`, `lid-lsp` | `--results GLOB` or `--no-results`; `lid_check`'s `results` (`[]` for none); an `--only` or `checks` parameter without `proven-coverage` |
| `base` | `lidc check`, `lid_check`, `lid-lsp` | `--base REV` or `--no-base`; `lid_check`'s `base` (`""` for none); an `--only` or `checks` parameter without `lost-links` |
| `ears_lint.imprecise_terms` | the [`ears-lint`](checks.md#ears-lint) check | |

Without `checks`, every check runs except the [opt-in checks](checks.md#opt-in-checks) `ears-lint` and `code-coverage`. `enable` adds checks to that set (or to `checks`), so `enable: [ears-lint]` turns the lint on without listing every other check. `ears_lint.imprecise_terms` lists words and phrases a spec line should not use, matched as whole words ignoring case; it is empty unless you set it.

`baseline` is relative to the project root and written by `lidc check --write-baseline` (see [Baselines](cli.md#baselines)). `results` lists JUnit XML paths or globs (`*`, `**`) relative to the project root, read as [`lidc check --results`](cli.md#proving-coverage-with-test-results) reads them, and adds [`proven-coverage`](checks.md#proven-coverage) findings. `base` is a git revision such as `main`, compared with as [`lidc check --base`](cli.md#guarding-against-lost-links) does, and adds [`lost-links`](checks.md#lost-links) warnings. With them the editor shows a failing test or a lost link too. Setting either is what turns its check on, whatever `checks` lists; `--only` or the `checks` parameter that leaves the check out turns it off for that run. The editor reads the results and the revision when it reloads the project, and it also watches the files `results` matches and the git refs (the checkout's `HEAD`, `refs/` and `packed-refs`, wherever git keeps them: in a linked worktree, a submodule or a project below the repository's top they lie outside the workspace), so re-running the tests or moving the branch reloads it too. It extracts the base revision again only when the commit `base` names has moved. An entry that cannot be used (an unknown key such as `fail-on` for `fail_on`, a value of the wrong shape such as `checks: coverage` for `checks: [coverage]`, an unknown check ID in `checks` or `enable`, a severity other than `error`, `warning` or `info`, a baseline path or a `results` entry that is absolute or contains `..`, or a `base` that is empty or starts with `-`) is ignored and reported as a `schema` error, like the other [repairs](#load-errors-and-repairs). Those reports are shown even when `settings.checks` leaves `schema` out; an explicit `--only` or `checks` selection without `schema` leaves them out. A configured baseline that `lid-lsp` cannot read is skipped, so the editor then shows every finding, with a `schema` error on the `baseline:` line of `index.yaml` that names the file and says why. Likewise a `results` pattern that matches no file, a file that is not JUnit XML or one outside the project, or a `base` that git cannot read adds none of its findings, and adds a `schema` error on its own line of `index.yaml` (`results:` or `base:`) that says why; the editor shows the other findings. `lidc check` and `lid_check` report each of these as an error.

### Segment statuses

| Status | Meaning |
|---|---|
| `UNMAPPED` | Known to exist; intent not yet written down. |
| `MAPPED` | Intent written down; not yet audited against the code. |
| `AUDITED` | Intent audited against the code. |
| `OK` | Code matches intent. |
| `PARTIAL` | Partly implemented. |
| `BROKEN` | Code contradicts the intent. |
| `STALE` | Intent or code has moved on and the docs need updating. |
| `OBSOLETE` | No longer relevant; kept for history. |
| `MERGED` | Absorbed into another segment, named by `merged_into`. |

The usual progression is `UNMAPPED` → `MAPPED` → `AUDITED` → `OK`. Status names are upper case in the file; `ok` is
not a status and is read as `UNMAPPED`.

### Full example

```yaml
schema_version: 2
last_updated: 2026-11-30

taxonomy:
  core: [auth, payment]
  experimental: [recommendations]
  legacy-auth: standalone

arrows:
  auth:
    status: OK
    detail: auth/overview.md
    audited: 2026-11-28
    audited_sha: 60282e4
    blocks: [payment]

  payment:
    status: PARTIAL
    detail: payment/overview.md
    children: [gateway]
    blockedBy: [auth]
    next: Add refunds (PAYMENT-007 to PAYMENT-009).
    drift: Retries are hard-coded to 3; the LLD says configurable.

  gateway:
    status: MAPPED
    detail: payment/gateway.md
    parent: payment

  recommendations:
    status: UNMAPPED
    sampled: 2026-11-02
    detail: recommendations/overview.md

  legacy-auth:
    status: MERGED
    detail: legacy-auth/overview.md
    merged_into: auth

unmapped:
  docs:
    intent:
      - docs/intent/search/search-design.md
```

## Arrow docs

An arrow doc is a Markdown file under `docs/arrows/` that a segment's `detail:` points to. It describes the segment in prose and lists its artifacts under `## References`:

```markdown
# auth

## Overview

Password login and session management.

## References

### HLD
- `docs/high-level-design.md` §Authentication

### LLD
- `docs/intent/auth/auth-design.md`

### EARS
- `docs/intent/auth/auth-specs.md`

### Tests / Evals
- `tests/auth/`
- `evals/login.json` — login eval suite

### Code
- `src/auth/`
```

- Each `###` subsection is named by its first word, which must be exactly `HLD`, `LLD`, `EARS`, `Tests` or `Code`. Text after the first word is a description, so `### Tests / Evals` is a `Tests` section. A heading that also names a second section (`### LLD and EARS`) counts as neither, and so does an unrecognised heading; both are reported by `arrow-doc-structure`.
- A bullet is a path if it contains `/` or has a known file extension (`md`, `yaml`, `yml`, `rs`, `ts`, `tsx`, `py`, `go`, `java`, `scala`). When the bullet has a code span, the first code span is the path; otherwise the text before the first `§`, `—`, `–` or `;`, up to its first space, so a note after a bare path (`docs/high-level-design.md (System Design)`) is not part of it. Other bullets are prose and are ignored.
- A nested bullet is a bullet of its own and does not change its parent: in `- docs/a.md` with a sub-bullet `- see the
  overview`, the parent is the path `docs/a.md` and the prose sub-bullet is ignored, and a label bullet such as
  `- Design docs:` can list its paths as sub-bullets.
- Paths are relative to the project root.
- `path.md §Section` points at a section of a document. Only the path is checked to exist.
- Bullets under `### Tests` and `### Code` also decide [which files count as tests and code](#which-files-count-as-tests-and-code).
- The references may instead, or as well, be a table under `## References` whose first column names the artifact and
  whose second holds the paths in code spans:

  ```markdown
  | Artifact | Location |
  |---|---|
  | HLD sections | `docs/high-level-design.md` |
  | LLD | `docs/llds/http-server.md` |
  | EARS specs | (none yet — pending `docs/specs/http-server.md`) |
  | Source | `src/server.rs` |
  ```

  A row, the header row included, counts for the section a word of its first column names, ignoring case: `HLD`,
  `high-level` or `high level`; `LLD` or `design`; `EARS` or `spec…`; `test…` or `eval…`; `code`, `source` or `src`.
  A label naming two sections (`Design spec`), or none, adds nothing, and so does a row with no path (`(none yet)`).
  Every code-span path in the other columns is a reference, except one right after the word "pending", which names a
  file not written yet, and a code span with a space in it (`GET /health`), which is not a path. A path both listed and tabled is one reference. A table under an unrecognised `###` heading is
  not read, as its bullets are not.

## Spec files

Spec files are named `<segment>-specs.md` and live under `docs/intent/`. Each requirement is one line:

```markdown
---
prefix: AUTH
---

# auth specs

**LLD**: docs/intent/auth/auth-design.md

- [x] **AUTH-001**: When a user submits valid credentials, the system shall create a session.
- [x] **AUTH-002**: The system shall expire a session after 30 minutes of inactivity.
- [ ] **AUTH-003**: When a user fails to log in 5 times in 10 minutes, the system shall lock the account.
- [D] **AUTH-004**: The system shall support biometric login.

**Implementing artifacts**:
- src/auth/session.rs
- src/auth/login.rs
```

### Spec lines

A spec line matches `^- \[([ xD])\] \*\*(ID)\*\*: (.+)$`: it starts at column 1 with `-`, a space, the marker in brackets, a space, the ID in bold, a colon, a space and the text. The marker may also be written in backticks, as upstream LID's own specs do (``- `[x]` **AUTH-001**: …``); editing the status keeps that form.

| Marker | Status | Rule |
|---|---|---|
| `[ ]` | open | Must not be cited from tests or code (`spec-status-counts` warning). |
| `[x]` | implemented | Needs at least one citation from a test (`coverage` warning). Citations from code do not count. |
| `[D]` | deferred | Must not be cited from tests or code (`spec-status-counts` warning). |

A line that is clearly meant as a spec but misses the form is not loaded and is reported as a `spec-id-format` error, so it is never dropped silently. Examples: an ID without the bold (`- [x] AUTH-001: …`), an indented line, a `*` or `+` bullet, no space after `-`, `[X]` or another marker, a lowercase ID, `**AUTH-005:**` (colon inside the bold), no colon after the ID, extra spaces or no text after the colon, and an ID that is not a valid [spec ID](#spec-ids) (`**CORE-ABC**` in a `CORE` file). A label is taken as a meant spec only when it is all upper or all lower case and either ends in an all-digit segment (`core-040`, `AUTH-001`) or starts with the file's prefix and a hyphen, compared ignoring case (`CORE-ABC` or `core-abc` in a `CORE` file). The file's prefix here is its `prefix:` or the one its folders under `docs/intent/` imply. So task items such as `- [ ] **Follow-up**: …`, `- [x] **Phase-1a**: …`, `- [ ] **e2e-tests**: …` or `- [ ] **TODO-NEXT**: …` in a `CORE` file are ordinary text. An unbolded label is matched only in upper case, right after the marker and followed by `: ` and text, and then any such label meant as a spec ID is read as an unbolded spec ID and reported, acronyms included: `- [ ] UTF-8: …` and `- [x] ISO-8601: …` are errors. Reword such an item (`- [ ] Check UTF-8: …`) to keep it ordinary text.

Lines inside fenced code blocks (```` ``` ```` or `~~~`) and HTML comments (`<!-- … -->`) are examples or commented-out text: they are not loaded, checked or rewritten. A fence or comment that is never closed hides nothing.

### Prefix

The optional frontmatter `prefix:` declares the prefix the file's IDs use. When it is present, an ID that does not start with `<prefix>-` is a `spec-id-format` warning.

The segment's design doc can declare `prefix:` in its frontmatter too, as LID 1.4's template does (`task-tracker/task-tracker-design.md` with `prefix: TASK`). That prefix need not match the folder name. It counts when the design docs in the spec file's folder declare exactly one prefix between them.

The path implies a prefix as well: the folder names under `docs/intent/`, uppercased and joined with `-`. `docs/intent/payment/gateway/gateway-specs.md` implies `PAYMENT-GATEWAY`.

The file's effective prefix, which editors use to suggest the next free ID, is the first of these that applies:
1. the specs file's `prefix:`, unless it is blank;
2. the design doc's `prefix:`;
3. the path-derived prefix.

An ID belongs to the spec file whose effective prefix is the longest one it starts with, followed by `-`: `AUTH-UI-001` belongs to an `AUTH-UI` file before an `AUTH` one, and `AUTHZ-001` to neither. `spec-id-format` warns when an ID is defined in a file it does not belong to, and the editor's quick fix for an undefined citation adds the ID to the file it belongs to.

`path-coherent-prefix` warns when the specs file's `prefix:` differs from the design doc's. When the design doc declares no prefix, it warns when the specs file's `prefix:` differs from the path-derived one.

### Next ID

The optional frontmatter `next: <n>` records the highest number issued so far plus one, so an ID that was deleted is not offered again: "Deleted IDs are not reused". `lid_next_spec_id` and editor completion never offer a number below it, and `lid_add_spec` and the editor's "Add ID" quick fix move it past the number they add. `next:` is advisory: `lid_add_spec` still adds an explicit ID below it, to fill a gap on purpose, and returns a warning that the number may have been issued before. Nothing writes `next:` for you; add it to a specs file to turn the protection on. The value must be a whole number: `next: 43 # keep` is a `spec-id-format` error at its line, and until it is fixed `lidc next-id` and `lid_next_spec_id` fail, completion offers no ID, and `lid_add_spec` writes nothing. Without it, the next ID is one past the highest number in use with that prefix anywhere in the project. Nested prefixes count separately (`AUTH-UI-003` does not raise the next `AUTH` number), the number keeps the width of the existing IDs, and the first ID of a prefix is `-001`.

### LLD and implementing artifacts

- `**LLD**: <path>` on its own line names the design doc the specs come from.
- `**Implementing artifacts**:` on its own line starts a bullet list of files that implement the specs, relative to the project root. A bullet may be labelled and list several files in code spans (`- UI: `a.tsx`, `b.tsx``); each span that looks like a path is one file. The list ends at the first line that is not a bullet or blank. `implementing-artifacts` reports paths that do not exist.

### Spec IDs

A spec ID matches `^[A-Z][A-Z0-9]*(?:-[A-Z0-9]+)+$` and contains at least one digit somewhere. There is no numbering or zero-padding rule.

| ID | Valid | Why |
|---|---|---|
| `AUTH-001` | yes | |
| `AUTH-1` | yes | No padding needed. |
| `AUTH-UI-001` | yes | Several groups. |
| `PAYMENT-GATEWAY-12` | yes | Path-coherent prefix. |
| `X1-A` | yes | The digit can be anywhere. |
| `CORE-ABC` | no | No digit. |
| `auth-001` | no | Lower case. |
| `AUTH001` | no | No `-` group. |
| `1AUTH-001` | no | Starts with a digit. |

IDs must be unique across the project. Once assigned, an ID should not be reused for a different requirement.

## Citations

Tests and code cite specs, which links them to the requirements they implement or verify.

### `@spec` in comments

```rust
// @spec AUTH-002
fn expire_idle_sessions(store: &mut SessionStore) { … }
```

```python
# @spec AUTH-001, AUTH-002
def test_login_creates_session(): ...
```

```sql
CREATE INDEX sessions_by_user ON sessions (user_id); -- @spec AUTH-002
```

- `@spec` is case-sensitive and is followed by whitespace and one or more IDs, separated by commas and/or whitespace (`@spec AUTH-001, AUTH-002`).
- The list ends at the first token that is not a spec ID, so prose after it is not cited: in `// @spec AUTH-001 — hashes with SHA-256` only `AUTH-001` is cited. Punctuation glued to an ID (`:`, `.`, `)`, …) does not stop the ID being cited, but ends the list after it: `// @spec AUTH-001: hashes with SHA-256` cites `AUTH-001`. The rule is purely lexical: an ID-shaped word directly after the list, with only whitespace between, is part of it, so `// @spec AUTH-001 SHA-256` cites `SHA-256` too. Separate prose from the list with `—` or `:`. An ID-shaped token with no digit does not end the list but is not cited either: `@spec A-B, A-1` cites `A-1`.
- Several citations on adjacent lines are fine.

In code files, the `@spec` must be inside a comment, using the comment syntax of the file's extension:

| Extensions | Line comment | `/* … */` and `*` lines |
|---|---|---|
| `rs` `go` `java` `scala` `sc` `sbt` `kt` `kts` `swift` `cs` `c` `cpp` `h` `hpp` | `//` | yes |
| `ts` `tsx` `js` `jsx` `mjs` `cjs` `mts` `cts` `proto` `dart` `groovy` `gradle` | `//` | yes |
| `zig` | `//` | no |
| `py` `rb` `sh` `bash` `zsh` `fish` `ps1` `ex` `exs` | `#` | no |
| `php` | `//` or `#` | yes |
| `tf` `hcl` | `#` or `//` | yes |
| `sql` | `--` | yes |
| `lua` `hs` | `--` | no |
| `clj` `cljs` `cljc` | `;` | no |

In Clojure only `"` starts a string; `'` and `` ` `` are quote forms.

- A trailing comment counts (`fn x() {} // @spec AUTH-001`).
- Inside a comment, an `@spec` within a code span (between backticks) is prose about the syntax, not a citation: `/// write `@spec AUTH-001` above the test` cites nothing. When the span's text starts or ends with a space, as when a stray backtick pairs with a later one (``// don't use ` here; @spec AUTH-001 (see `x`)``), the editor shows a `dropped-citation` hint on the `@spec`.
- A mention inside a string literal does not, so a test fixture such as `s = "# @spec AUTH-001"` is not a citation. In Rust, raw strings (`r"…"`, `r#"…"#`, and the `br`/`cr` forms) count as string literals too, as do C# verbatim strings (`@"…"`, `$@"…"`, where `""` is a quote) and C/C++ raw strings (`R"(…)"`, `R"x(…)x"`).
- Strings and comments that span lines are followed from line to line, so a `@spec` on a line inside a multi-line string does not count. That covers a `"""…"""` string (and `'''…'''` where `'` delimits strings: Python, Ruby, shell, JavaScript), a Rust raw string, a C# verbatim or C/C++ raw string, a `"…"` string left open at the end of a line in Rust, the `#`-comment languages, PHP and Clojure, and a `` `…` `` string in Go and the JavaScript family, where `${…}` interpolations (with their own strings and templates) and regex literals (`/"/`, `` /```/ ``) are followed too. In other languages a `"…"` string cannot span lines, so a lone quote ends with its line; a `'…'` string always does, so an apostrophe in a heredoc or in prose hides nothing after it. Inside a string `\` escapes the next character, except in SQL and in shell and PowerShell `'…'` strings; PowerShell escapes with `` ` `` instead, and in shell and PowerShell the escape works outside strings too (`\"`, `` `" ``).
- A Python docstring, a `"""` or `'''` (with or without a prefix such as `r"""`) that starts its line, is read as before: each of its lines on its own, so a `# @spec` line in a module, class or function docstring cites, and a bare `@spec` in its prose does not. A triple-quoted string that is assigned or passed on the same line (`FIXTURE = """…`, `write("""…`) is a string: nothing in it cites. One that starts its own line is read as a docstring, even as an argument.
- Every line of a `/* … */` comment counts, whether or not it starts with `*`, so a multi-line JSX comment (`{/* … @spec UI-001 */}`) cites. Other block forms (`--[[ ]]`, `{- -}`, `<# #>`) and heredocs are not recognised.

Files of any other type except JSON (Markdown, YAML, TOML, `Makefile`, …) have no comment rule, so any `@spec` in them is read. Whether such a citation counts depends on whether the file is a test or code; see [below](#which-files-count-as-tests-and-code).

### Citing from JSON files (`spec_ids`)

Eval suites written as JSON cite specs per assertion, with a `spec_ids` array:

```json
{
  "evals": [
    {
      "prompt": "Add a login form",
      "assertions": [
        { "text": "the form posts to /session", "spec_ids": ["AUTH-001", "AUTH-002"] }
      ]
    }
  ]
}
```

- Every `.json` file is read (the extension is case-sensitive, so `.JSON` is not). The `"spec_ids"` key is found at any depth, so arrays under `follow_up.assertions` count too.
- Each string in the array that is a valid spec ID is a citation, on the line where the ID is, so a pretty-printed array spread over several lines works. Other strings are skipped, and the first element that is not a string ends the list. The editor shows a `dropped-citation` hint on each skipped string and on the element that ends the list.
- As with `@spec`, a citation counts for `coverage` and `reverse-orphan` only when the file is a test or code. `evals/evals.json` is a test; `data/evals.json` is not, unless an arrow doc lists it.
- `spec_ids` is the only citation syntax in JSON. `@spec` text inside a JSON string (a prompt or a fixture) cites nothing.

YAML eval files have comments and cite with `# @spec AUTH-001`.

### Which files count as tests and code

Only citations from tests and code are evidence. `coverage` needs a citation from a test; `reverse-orphan` and `spec-status-counts` read citations from tests and code. Citations anywhere else, such as in prose docs, are ignored by these checks.

By convention:

- A file is a **test** when a directory in its path, relative to the project root, is named `tests`, `test` or `evals`, or its file name contains `.test.`, `.spec.` or `_test.`, or starts with `test_` (`login.test.ts`, `auth.spec.ts`, `session_test.go`, `test_login.py`).
- A file is **code** when its extension is in the comment-syntax table above.
- Markdown and YAML (`.md`, `.yaml`, `.yml`) are never code, and not tests, wherever they are. The exception is YAML under an `evals` directory, which is a test: `evals/c1/case.yaml` citing `# @spec AUTH-001` covers `AUTH-001`.
- Everything else is neither.

When a project's layout does not match the conventions (`src/uiTest/`, `Foo.Tests/`, `scenarios/`, a shell smoke test), list the file or directory in an arrow doc's `## References` under `### Tests` or `### Code`, or in a `Tests`/`Code` row of its references table:

```markdown
## References

### Tests / Build checks
- `checks/smoke.sh`
- `scenarios/` — data-driven cases

### Code
- `deploy/k8s.yaml`
```

- An entry covers the file it names, or everything under the directory it names (`scenarios/` covers `scenarios/a/b.yaml` but not `scenarios-old/a.yaml`). There are no globs, and `reference-coherence` checks that every entry exists.
- A declaration applies to any file type: a Markdown test plan or a YAML suite listed under `### Tests` is a test.
- The order is: listed under `### Tests`, then a test by convention, then listed under `### Code`, then the other conventions. So a directory listed under `### Code` (`crates/core/`) keeps the tests inside it, and a path listed under both is a test.
- A bullet counts only when it reads as a path (it contains a `/` or has a known extension). A bare `Makefile` is not read; write `./Makefile`, or list the directory that holds it.

Put together, each file is classified like this:

```mermaid
flowchart TD
    F["A file that cites a spec"] --> Q1["1. Listed under ### Tests?"]
    Q1 -- no --> Q2["2. A test by convention?<br/><small>tests, test or evals directory, or a test file name;<br/>for .md and .yaml, only YAML under evals</small>"]
    Q2 -- no --> Q3["3. Listed under ### Code?"]
    Q3 -- no --> Q4["4. Markdown or YAML?"]
    Q4 -- no --> Q5["5. Extension in the comment-syntax table?"]
    Q1 -- yes --> TEST(["test"])
    Q2 -- yes --> TEST
    Q3 -- yes --> CODE(["code"])
    Q5 -- yes --> CODE
    Q4 -- yes --> NONE(["neither: ignored by the checks"])
    Q5 -- no --> NONE
```

### Ignore rules

Citations are found by walking the whole project with the same rules as ripgrep and fd:

- `.gitignore`, the global gitignore and `.git/info/exclude` apply only inside a git repository.
- `.ignore` files apply anywhere, in or out of git.
- Hidden files and directories (names starting with `.`, such as `.github/`) are never scanned.
- Files that are not valid UTF-8 are skipped.
- A directory below the root that has its own `docs/arrows/index.yaml` is a separate LID project (a test fixture, for example) and is not scanned.

## Stamps

`docs/arrows/stamps.yaml` records which implemented specs someone reviewed against the tests that cite them, and what
those looked like then. [`lidc stamp`](cli.md#lidc-stamp) and `lid_stamp` write it; the
[`staleness`](checks.md#staleness) check reads it. Commit it with the project. Without it, `staleness` reports nothing.

```yaml
version: 1
stamps:
  AUTH-001:
    hash: 3f2a9c0d41e7b865
    verdict: ok
```

`version` must be `1`. Each entry under `stamps` is a spec ID with its `hash` and a free-text `verdict` (default
`ok`).

The hash is FNV-1a (64 bits, 16 hex digits) over the spec's text with runs of whitespace collapsed to one space, then,
for each test citation of the spec, sorted by root-relative path and then block text, the path and the citation's
**test block** with each line trimmed and blank lines dropped. Moving a block to other lines or re-indenting it keeps
the hash; editing the spec text, a line of the block, or moving the test to another file changes it.

The test block of a citation starts at the citation's line:

- The first non-blank line after it is the header, and its indentation is the block's base.
- Lines indented deeper than the base belong to the block.
- A later `@spec` citation (as the parser finds them, so not one inside a string) at the base indentation or less
  ends the block, and is not included.
- A non-blank line indented less than the base ends the block; it is included when it starts with a closer (`}`, `)`,
  `]` or the word `end`).
- A citation inside a body is one whose enclosing line (the nearest line above indented less) does not open a
  container (`mod`, `impl`, `class`, `object`, `describe`, `suite`, …). Its lines at the base are statements and belong
  to the block, so it runs to the closer of the enclosing body.
- Otherwise lines at the base (attributes, decorators, a signature) belong to the block until a deeper line has been
  seen; then a line at the base that is not a closer ends the block and is not included.
- A closer at the base that is a `}` or `end` and closes every bracket opened on the block's lines at the base is
  included and ends the block. Any other closer at the base (`) {`, `):` or `)]` ending a multi-line signature or
  attribute) is included and the block goes on.
- The end of the file ends the block.

So a Rust `#[test] fn … { … }` runs to its closing brace, a Python `def` to the next line back at its indentation, and a
citation inside a function body to the brace that closes the function.

## Decision docs

Decision docs record one decision each, outside the LLD's decision table.

- Project-level decisions go in `docs/decisions/`.
- Decisions for one segment go in `docs/intent/<segment>/decisions/`. The folder name above `decisions/` is the segment.

```markdown
# Store sessions server-side

Sessions live in Redis, keyed by an opaque token, rather than in signed cookies…
```

`decisions-structure` warns when a decision doc has no H1, when its folder is not a registered segment, or when it contains `@spec` (decision docs explain choices; they do not cite specs). List them with [`lidc decisions`](cli.md) or the `lid_list_decisions` [MCP tool](mcp.md).

LLDs record decisions in a `## Decisions & Alternatives` table. `lld-decisions` warns when an LLD has no rows there, unless its node has a non-empty `decisions/` folder. A table with only its header row, as `lidc init` writes it, is an info rather than a warning.

## Schema versions

| `schema_version` | Layout | Supported |
|---|---|---|
| 1 | `docs/specs/` and `docs/llds/`, flat (LID 1.0 and 1.1) | Yes: read and checked; see below |
| 2 | `docs/intent/` tree, as on this page (LID 1.2 and later) | Yes |

An unsupported version stops every tool with an error; there is no partial load.

### Schema 1 projects

A `schema_version: 1` index has the same fields as version 2 (without `parent` and `children`, which it does not use). What differs is where the intent documents are:

- **Spec files:** every Markdown file under `docs/specs/`, with or without the `-specs` suffix, plus any other Markdown file an arrow doc lists under `### EARS`.
- **Design docs:** every Markdown file under `docs/llds/`, plus any other an arrow doc lists under `### LLD`.
- **Segments:** a spec file or design doc belongs to every segment whose arrow doc lists it, so a file several arrow docs list belongs to each of them, and `lidc impact` reports them all. One no arrow doc lists belongs to the segment it is named after: `docs/specs/<segment>.md`, `docs/llds/<segment>.md`, `<segment>-specs.md` or `<segment>-design.md`.
- **`unmapped`:** `unmapped.docs.specs` and `unmapped.docs.llds` may list bare file names, as LID 1.1's schema does; they are read relative to `docs/specs/` and `docs/llds/`.

Spec lines, IDs, citations, arrow docs and every check work as for version 2; checks about the `docs/intent/` tree (such as `path-coherent-prefix`) find nothing to report. Editing existing specs works too. A segment's spec file and design doc are the ones its arrow doc lists under `### EARS` and `### LLD`, else `docs/specs/<segment>.md` and `docs/llds/<segment>.md`; `lid_add_spec` and `lid_append_to_design_doc` write to those. Adding a segment, or creating a spec file or design doc for one, writes the version-2 tree, so `lid_add_segment`, and `lid_add_spec` and `lid_append_to_design_doc` for a segment without that file, refuse a version-1 project; migrate it with LID's `/update-lid` first.
