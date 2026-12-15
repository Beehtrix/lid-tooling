# Architecture

This page is for people who want to know how the tools work, or who want to build a client of their own. You don't need
it to use them.

![lid-core parses the project and runs the checks. lidc, lid-lsp and lid-mcp are built on it, so the editor, CI and agents all get the same answers.](assets/tools.svg)

## One core, three binaries

Everything that understands a LID project lives in one Rust library, `lid-core`. The three binaries are thin layers
over it, each speaking a different protocol:

| Crate | Kind | Speaks | Used by |
|-------|------|--------|---------|
| `lid-core` | library | Rust API | the three binaries |
| `lid-cli` | binary `lidc` | command line, text or JSON | people, CI, scripts, the IntelliJ plugin's **Initialize** action |
| `lid-lsp` | binary | Language Server Protocol over stdio, plus the Navigator protocol | VS Code, IntelliJ IDEA (through LSP4IJ), Orca |
| `lid-mcp` | binary | Model Context Protocol over stdio | AI coding agents |

A fifth crate, `lid-conformance`, is not shipped: it is the test harness that checks the three binaries against one
contract (see [below](#lid-conformance)).

`lid-core` does six things:

- **Discover and parse** the project: find `docs/arrows/index.yaml` by walking up from a directory, then load
  segments, arrow docs, design docs, spec files, decision docs and every citation in the source tree, respecting
  `.gitignore` and `.ignore`.
- **Check** it: the nineteen [checks](checks.md), each a function from the loaded project to a list of findings. `staleness` also reads the stamps file and the test files its specs are cited from. Two are opt-in, `lost-links` runs only with a base revision (it compares the project with itself at a git revision read from git as committed), and `proven-coverage` only with JUnit XML test results.
- **Build the graph** that the [Intent Navigator](navigator.md) draws.
- **Answer queries**: specs by segment, prefix, status or ID, the citations of an ID, the next free ID, the specs and
  segments a set of changed files touches, and what each check guards. `lidc specs`, `refs`, `next-id`, `impact` and
  `explain` and their `lid-mcp` twins all call these.
- **Baseline and fix** findings: record the findings a project accepts for now and split new ones from them
  (`lidc check --baseline`, `lid_check`), and turn fixable findings into spec-marker changes (`lidc fix`, `lid_fix`,
  the same changes as `lid-lsp`'s quick fixes), and stamp reviewed specs with a hash of their text and citing tests
  (`lidc stamp`, `lid_stamp`).
- **Edit** it: add segments and specs, change statuses and notes. Every edit is validated first, and `index.yaml` is
  rewritten in place so that its comments and formatting survive.

Because the editor, CI and agents all call the same functions, a finding in one shows up in the others. An edit made
in the Navigator follows the same rules as one made through `lid-mcp`.

```mermaid
graph TB
  subgraph clients[Clients]
    vscode[VS Code extension]
    ij[IntelliJ plugin]
    orca[Orca plugin]
    agent[AI coding agent]
    ci[CI / terminal]
  end
  subgraph bins[Binaries]
    lsp[lid-lsp]
    mcp[lid-mcp]
    lidc[lidc]
  end
  core[(lid-core)]
  files[(docs/ and source tree)]
  vscode -- LSP --> lsp
  ij -- LSP via LSP4IJ --> lsp
  orca -- LSP --> lsp
  orca -. offers .-> mcp
  agent -- MCP --> mcp
  ci --> lidc
  ij -. Initialize .-> lidc
  lsp --> core
  mcp --> core
  lidc --> core
  core --> files
```

## lid-lsp

`lid-lsp` loads the project as soon as the client sends `initialized`, before any file is opened. From then on it keeps
one loaded snapshot of the project.

**Reloading.** The snapshot is rebuilt when a file is saved, and when the client reports a change to a watched file.
`lid-lsp` asks the client to watch every file a finding can come from: `**/*.md`, the YAML under `docs/arrows/`
(`index.yaml`, `stamps.yaml`), YAML eval cases under an `evals` directory, `**/*.json`, and every extension `lid-core`
counts as code (`CODE_EXTENSIONS` in `crates/lid-core/src/parse/source.rs`). With `settings.results` or `settings.base` it
also watches the JUnit files and the git refs they read, and it keeps the base project by commit, so a reload that
has not moved the base skips `git archive`. A batch of changes made up only of JSON and code files the citation scan
skips (ignored, hidden, in a nested project or outside the project, such as build output under `target/`), other than the baseline, reloads
nothing; any other file always reloads. Bursts of changes are debounced: the reload runs 300 ms after the last one. Each reload
runs the project's checks (`settings.checks`, else all but the opt-in ones), sets aside what `settings.baseline` records, and publishes the findings per file, for open and closed files alike. A finding that involves a second
place, such as the first definition of a duplicated spec ID, carries it as the diagnostic's related information. Open
buffers are also checked as you type, for unknown citations, uncovered specs and out-of-date markers. A reload that has
been overtaken by a newer one is dropped, and the check, store and publish of a reload happen under one lock, so an
older snapshot never replaces a newer one. `formal/lid-lsp/LspReload.tla` models this. Loading, and the requests that
read other files from disk (references, rename and code actions read every file citing a spec), run on blocking threads,
so they do not hold up the async workers serving other requests.

**Language features.** Hover, go-to-definition, find references, rename, completion, workspace symbols, code lenses
with citation counts, quick fixes, document links, outline symbols and semantic highlighting all work on spec IDs, in
specs, in `@spec` comments and in JSON `spec_ids`.

**The Navigator protocol.** On top of LSP, `lid-lsp` serves the Intent Navigator. A server that supports it
advertises `capabilities.experimental.lidNavigator.version = 1`.

| Message | Direction | Purpose |
|---------|-----------|---------|
| `lid/graph` | request, client → server | Returns the graph: nodes with status, spec counts and files; `blocks` and `child` edges; clusters. While the last load failed, or panicked inside the server, it answers that load error (an internal error) instead of a graph, until a load succeeds; it does not retry discovery |
| `workspace/executeCommand` | request, client → server | One of `lid.navigator.addSegment`, `updateSegment`, `removeConnection`, `addSpec`, `setSpecStatus`, each taking one object argument and returning `{ message }`, plus a `warning` when the edit was written but reloading the project after it failed (the client is still sent `lid/graphChanged`) |
| `lid/graphChanged` | notification, server → client | Sent after every reload; the client asks for the graph again |
| `lid/checkSummary` | notification, server → client | The counts of errors, warnings and infos, per file and in total, for a status bar. Sent only when the client passes `initializationOptions.checkSummary: true`, and only when the counts change. The counts are those of the last load, so `staleness` warnings from unsaved edits show in the diagnostics before they do here. A load that fails inside the server itself is a `loadError` whose message points at the log |

The page itself, `extensions/navigator-ui`, is built once and hosted by every editor. The host only relays messages
between the page and `lid-lsp`, and only lets `lid/graph` and `workspace/executeCommand` through. Any editor that can
show a web page and talk to a language server can host it. `extensions/navigator-ui/README.md` describes the bridge.

## lid-mcp

`lid-mcp` exposes the project to agents as [21 MCP tools](mcp.md): read the status, segments, specs and decisions,
search, find citations, get the next free spec ID, map changed files to the specs they touch, run the checks, apply their
marker fixes, and add or update segments and specs. Each check's explanation is also served as a `lid://checks/<id>` resource.

Every tool call reads the project from disk, so files an agent edits with its own tools are seen by the next
`lid_check`. [MCP server](mcp.md) has the details.

## lid-conformance

`lid-conformance` (`publish = false`) is a bug-finding harness. It runs under `cargo test --workspace` like any other
crate.

- `src/model.rs` is a reference model of the LID format and of seven checks (`lld-decisions`, `spec-id-format`,
  `coverage`, `reverse-orphan`, `spec-status-counts`, `dag`, `path-coherent-prefix`), written from
  [Project layout](project-layout.md) and [Checks](checks.md) without using `lid-core`'s parser, so that it is a
  second, independent reading of the same rules.
- `src/generate.rs` generates whole projects for property tests, including segment names that are prefixes of each
  other, `blocks` cycles and near-miss spec lines.
- `src/surfaces/` drives `lid-core`, `lidc`, `lid-mcp` and `lid-lsp` through their real interfaces and reduces what each
  reports to one normalised form. It builds the binaries it spawns, or uses the ones in `LID_BIN_DIR`.

The tests compare them: `differential_model` (model against `lid-core`), `cross_surface` (the same findings on every
surface), `query_surfaces` (each `lidc` query command against its `lid-mcp` twin), `mcp_state_machine` (random
sequences of `lid-mcp` writes and edits behind its back), and `agent_contract`, example tests of the contract in
lid-tooling's own specs under `docs/intent/`. `corpus` is a field test on real projects, run only on request.
[Development](contributing.md#conformance-harness) has the commands.

## The editor plugins

The plugins are deliberately thin. Each starts `lid-lsp`, passes `checkSummary: true` to get a status bar, and hosts
the Navigator page.

| Plugin | Finds `lid-lsp` | Adds |
|--------|-----------------|------|
| [VS Code](vscode.md) | `lid.serverPath`, then the binary bundled in the VSIX, then `PATH` | TextMate grammars for `@spec` and spec lines, the **Initialize Project** command |
| [IntelliJ IDEA](intellij.md) | `lid.serverPath`, then `server/lid-lsp-<target>` in the plugin, then `PATH` | A status bar widget with a findings popup, a structure view for spec files, the **Initialize LID Project** action (runs `lidc init`) |
| [Orca](orca.md) | `PATH` | Offers `lid-mcp` to every agent; a status item that opens `lidc check` in a terminal |

## Repository layout

```text
crates/
  lid-core/        parsing, checks, graph, edits
  lid-cli/         lidc
  lid-lsp/         the language server and the Navigator protocol
  lid-mcp/         the MCP server
  lid-conformance/ the conformance harness: reference model, generators, surface drivers
extensions/
  navigator-ui/    the Navigator page, shared by every host
  vscode/          the VS Code extension
  intellij/        the IntelliJ plugin
  orca/            the Orca plugin
  test-fixtures/   a small LID project used by the extension tests
docs/              this site, plus lid-tooling's own LID project (docs/arrows/, docs/intent/)
formal/            TLA+ models (lid-lsp's reload)
scripts/           the bug-hunt and mutation-testing scripts, the install-script test
```

[Development](contributing.md) covers building, testing and releasing.
