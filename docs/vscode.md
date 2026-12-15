# VS Code

The LID extension connects VS Code to `lid-lsp`, so spec citations get hover, navigation, rename and completion, and every `lidc check` finding shows in the Problems panel. This page covers what it does, its commands and settings, and how to troubleshoot it. The same extension works in VS Code-based editors such as Cursor, Windsurf, VSCodium and Positron.

## Requirements and install

- VS Code 1.85 or later.
- Install from the [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=lid-tools.lid) (`lid-tools.lid`). Other editors install the VSIX from a GitHub release; see [Installation](installation.md#vs-code).
- `lid-lsp` is bundled in the Marketplace and release builds, so nothing else is needed.

The extension activates in a workspace that contains `docs/arrows/index.yaml`, or when you run one of its commands.

## Language server features

| Feature | How to use it |
|---------|---------------|
| **Hover** | Point at a spec ID in `@spec ID` or in a JSON `"spec_ids"` list. Shows the spec's text and status. |
| **Go to Definition** | `F12` on a cited spec ID. Jumps to the spec line. |
| **Find References** | `Shift+F12` on a spec ID. Lists every citation, `@spec` and JSON `spec_ids` alike. |
| **Rename** | `F2` on a spec ID. Renames it in the spec file and in every citation, including JSON `spec_ids` entries. |
| **Workspace symbols** | `Ctrl+T` / `Cmd+T`, then type part of a spec ID. Case-insensitive substring match. |
| **Completion** | After `@spec `: all known spec IDs. In a `*-specs.md` file, after `- [ ] **`: the next free ID for the file's prefix, never below the file's `next:` high-water mark. In an arrow doc, on a `### ` heading under `## References`: `HLD`, `LLD`, `EARS`, `Tests`, `Code`. |
| **Diagnostics** | Every `lidc check` finding, on its file whether the file is open or not, so the Problems panel matches `lidc check`. Findings that have a remediation show it as `Fix: …`. Open files are also checked as you type: code and test files for unknown `@spec` IDs, spec files for uncovered specs and status drift. A `dropped-citation` hint marks text that looks like a citation but is not read as one: an `@spec` hidden in a code span by a stray backtick, or a `spec_ids` entry that is not a valid ID or not a string. While a stamped spec or a test block citing it is edited, the spec's [staleness](checks.md#staleness) warning shows on the spec file, open or not. A finding about a duplicated spec ID links to the first definition as related information. A file that stops the project loading (say, `index.yaml` no longer parses) shows one `load` error. See [Checks](checks.md) for the full list. |
| **Citation counts** | A lens above each spec line, e.g. `3 citations · 1 test` or `no citations`, counting code and test citations. Click it to list them. |
| **Quick fixes** | From the lightbulb: add an unknown `@spec` ID to the spec file whose prefix owns it; mark a cited open spec implemented; mark an implemented spec open when nothing cites it. |
| **Index navigation** | In `docs/arrows/index.yaml`, `detail:` paths are links, and segment IDs in `blocks`, `blockedBy`, `children`, `parent`, `merged_into` and `taxonomy` go to their key (`F12`), list their mentions (`Shift+F12`) and show the segment's status and spec counts on hover. In arrow docs, the paths under `## References` are links. |
| **Outline** | Spec files list their specs, and `index.yaml` its segments with their status, in the Outline view and breadcrumbs. |
| **Highlighting** | `@spec`, every cited ID, and spec-line markers and IDs, from the server's own parser (semantic tokens) on top of the bundled grammar. Needs semantic highlighting on (`editor.semanticHighlighting.enabled`, which many themes turn on). Customise with `editor.semanticTokenColorCustomizations` (`"*.lidSpec"`) or the bundled `textMateRules` scopes. |

## Status bar

The `LID` item on the right of the status bar shows the result of the server's last full check, the same findings `lidc check` reports, following the project's [settings](project-layout.md#settings) (`checks`, `baseline`, and `results` and `base`, which add failing tests and lost links).

| Item | Meaning |
|------|---------|
| `LID: starting…` | The server is starting |
| `LID: 2 errors, 1 warning, 3 infos` | Finding counts by severity; only non-zero counts are shown |
| check mark and `LID` | No findings |
| `LID: load error` | The project does not load; the tooltip has the error |

The item changes when the server reloads, not while you type, so it says whether the files on disk pass. Click it to open the Problems panel. While the server is starting, stopped or failed, a click opens the LID output channel instead.

## Intent Navigator

Run **LID: Show Intent Navigator** from the Command Palette (`Ctrl+Shift+P` / `Cmd+Shift+P`). It opens in an editor tab. [Intent Navigator](navigator.md) describes the page itself.

The Navigator gets its graph from `lid-lsp` and sends every edit to it, so it needs the server running. If `lid.serverPath` points at an older `lid-lsp`, the panel says "This lid-lsp does not support the Navigator; update it or clear lid.serverPath".

## Commands

| Command | What it does |
|---------|--------------|
| **LID: Show Intent Navigator** | Opens the Navigator |
| **LID: Initialize Project** | Scaffolds a new LID project in a workspace folder (below) |
| **LID: Restart LID Server** | Restarts `lid-lsp` |
| **LID: Show Output Channel** | Opens the LID output, where the server's log goes |

### Initialize Project

**LID: Initialize Project** asks for a workspace folder (when there are several) and a first segment name, default `core`. The name must match `^[a-z]([a-z0-9-]*[a-z0-9])?$`: lowercase letters, digits and hyphens, starting with a letter and not ending with a hyphen. It then writes:

- `docs/arrows/index.yaml`, with the segment at status `UNMAPPED`;
- `docs/arrows/<segment>/overview.md`, whose `## References` point at the intent files;
- `docs/intent/<segment>/<segment>-specs.md`, with `prefix:` set to the segment name in upper case;
- `docs/intent/<segment>/<segment>-design.md`.

An intent file or arrow doc that already exists is kept, and the closing message lists it. It writes these files itself and does not need `lidc`. Unlike [`lidc init`](cli.md), it does not create `AGENTS.md` or `CLAUDE.md`. It refuses when `docs/arrows/index.yaml` already exists. When it is done it offers to open the Navigator.

## Settings

| Setting | Default | Description |
|---------|---------|-------------|
| `lid.serverPath` | `""` | Path to a `lid-lsp` binary. When empty, the extension uses the bundled binary, then `lid-lsp` on `PATH`. |
| `lid.trace.server` | `off` | Traces LSP messages to the output channel: `off`, `messages` or `verbose`. |

If no server is found, the extension says "Set `lid.serverPath` or install `lid-lsp` on PATH".

## When the server reloads

`lid-lsp` loads the project when it starts, before any file is opened, and reloads it:

- when you save a file;
- when a watched file changes on disk, for example after `git checkout` or an edit by an agent. The watched files are `*.md`, the YAML files under `docs/arrows/`, YAML eval cases under an `evals` directory, `*.json`, and code files with any extension `lidc` counts as code. A JSON or code file that `lidc` does not scan (one an ignore file or a hidden folder excludes, such as build output under `target/` or `node_modules/`, one in a nested LID project, or one outside the project) does not trigger a reload, unless it is the configured baseline.

Changes on disk to other file types show up at the next save or other reload. **LID: Restart LID Server** forces one.

## Troubleshooting

- **No status item or a plain `LID`, no diagnostics.** The workspace has no `docs/arrows/index.yaml`; the tooltip says so when the item is shown. Run **LID: Initialize Project** or [`lidc init`](cli.md).
- **Server did not start.** Run **LID: Show Output Channel**. A local `vsce package` build has no bundled server and needs `lid-lsp` on `PATH` or `lid.serverPath`.
- **More detail.** `lid-lsp` logs to stderr, which the output channel shows. Set the `RUST_LOG` environment variable (for example `RUST_LOG=debug`, default `info`) in the environment VS Code starts from, and set `lid.trace.server` to `messages` or `verbose` to see the LSP traffic.
- **The Navigator says the server is too old.** Clear `lid.serverPath`, or point it at a current `lid-lsp`.
