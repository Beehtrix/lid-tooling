# IntelliJ IDEA

The LID plugin connects JetBrains IDEs to `lid-lsp`, so spec citations get hover, navigation, rename and completion, and every `lidc check` finding shows in the editor. This page covers what it does, its action and setting, and how it finds the server. It works in IntelliJ IDEA, GoLand, PyCharm, RustRover, WebStorm and the other JetBrains IDEs.

## Requirements and install

- A JetBrains IDE at version 2024.3 or later (build 243+).
- The **LSP4IJ** plugin, which the LID plugin depends on. Installing from the Marketplace brings it in; for a disk install, install LSP4IJ first.
- Install from the [JetBrains Marketplace](https://plugins.jetbrains.com/plugin/32047-lid--linked-intent-development), or from a release zip; see [Installation](installation.md#jetbrains-ides).
- `lid-lsp` is bundled. `lidc` is not, and is needed only for **Initialize LID Project**.

The plugin activates for files in a project whose base directory contains `docs/arrows/index.yaml`. The language server starts when the project opens, so findings are there before you open a file.

## Language server features

| Feature | How to use it |
|---------|---------------|
| **Hover** | Point at a spec ID in `@spec ID` or in a JSON `"spec_ids"` list. Shows the spec's text and status. |
| **Go to Definition** | `Ctrl+B` / `Cmd+B` (or Ctrl/Cmd+click) on a cited spec ID. Jumps to the spec line. |
| **Find Usages** | `Alt+F7` on a spec ID. Lists every citation, `@spec` and JSON `spec_ids` alike. |
| **Rename** | `Shift+F6` on a spec ID. Renames it in the spec file and in every citation, including JSON `spec_ids` entries. |
| **Go to Symbol** | Search spec IDs across the project from **Navigate → Symbol**. Case-insensitive substring match. |
| **Completion** | After `@spec `: all known spec IDs. In a `*-specs.md` file, after `- [ ] **`: the next free ID for the file's prefix, never below the file's `next:` high-water mark. In an arrow doc, on a `### ` heading under `## References`: `HLD`, `LLD`, `EARS`, `Tests`, `Code`. |
| **Diagnostics** | Every `lidc check` finding, on its file whether the file is open or not, so the problems match `lidc check`. Open files are also checked as you type: code and test files for unknown `@spec` IDs, spec files for uncovered specs and status drift. A `dropped-citation` hint marks text that looks like a citation but is not read as one: an `@spec` hidden in a code span by a stray backtick, or a `spec_ids` entry that is not a valid ID or not a string. While a stamped spec or a test block citing it is edited, the spec's [staleness](checks.md#staleness) warning shows on the spec file, open or not. A finding about a duplicated spec ID links to the first definition as related information. A file that stops the project loading (say, `index.yaml` no longer parses) shows one `load` error. See [Checks](checks.md) for the full list. |
| **Citation counts** | A Code Vision entry above each spec line, e.g. `3 citations · 1 test` or `no citations`, counting code and test citations. Click it to list them. |
| **Quick fixes** | From the intention menu (`Alt+Enter`): add an unknown `@spec` ID to the spec file whose prefix owns it; mark a cited open spec implemented; mark an implemented spec open when nothing cites it. |
| **Index navigation** | In `docs/arrows/index.yaml`, Ctrl/Cmd+click or Go to Declaration on a `detail:` path opens the arrow doc, and on a segment ID goes to its key. Find Usages lists a segment's mentions, and Quick Documentation shows its status and spec counts. In arrow docs, the paths under `## References` are links. |
| **Structure view** | Spec files (`*-specs.md`) list their specs instead of headings. Other Markdown files keep their heading outline. |
| **Highlighting** | `@spec` and spec IDs in every supported language, and status markers in `*-specs.md` files, from the server's own parser (semantic tokens). Colours are under **Settings → Editor → Color Scheme → LID**. |

The server handles every file extension `lidc check` treats as code (Java, Kotlin, Groovy, Rust, Python, Go, TypeScript, JavaScript, Scala, Swift, C#, Ruby, C/C++, Objective-C, shell and PowerShell, SQL, Terraform/HCL, Protocol Buffers, PHP, Elixir, Haskell, Dart, Lua, Zig, Clojure), whichever IDE plugin opens the file, plus Markdown and YAML.

## Status bar

The **LID Check Summary** widget on the right of the status bar shows the result of the server's last full check, the same findings `lidc check` reports, following the project's [settings](project-layout.md#settings) (`checks`, `baseline`, and `results` and `base`, which add failing tests and lost links).

| Widget | Meaning |
|--------|---------|
| `LID: 2 errors, 1 warning, 3 infos` | Finding counts by severity; only non-zero counts are shown |
| `LID ✓` | No findings |
| `LID: load error` | The project does not load; the tooltip has the error |

The widget changes when the server reloads, not while you type, so it says whether the files on disk pass. Click it to open **LID Check Findings**, a list of the files with findings; choosing one opens it with its diagnostics. Hide the widget from the status bar's context menu.

## Intent Navigator

The **LID Navigator** tool window is on the right side of the IDE in a LID project. Opening it starts the language server if it is enabled and not running; a server you stopped or disabled stays stopped, and the window says so. [Intent Navigator](navigator.md) describes the page itself.

The Navigator gets its graph from `lid-lsp` and sends every edit to it. If `lid.serverPath` points at an older `lid-lsp`, the window says "This lid-lsp does not support the Navigator; update it or clear lid.serverPath".

Host difference: the Navigator redraws when the server reloads, and IntelliJ passes on a change made on disk by another tool (an agent, `git checkout`) when it refreshes the file, for example when the IDE regains focus.

## Actions

| Action | Where | What it does |
|--------|-------|--------------|
| **Initialize LID Project** | **Tools** menu | Runs `lidc init` in the project's base directory |

**Initialize LID Project** runs [`lidc init`](cli.md), so it needs `lidc`: beside the `lid-lsp` set in `lid.serverPath` when that is a path, else on `PATH` (as it is when `lid.serverPath` is a bare command name such as `lid-lsp`). It creates the segment `core` with its `index.yaml` entry, arrow doc and intent files, plus `AGENTS.md` and `CLAUDE.md`, then starts the language server and shows the status bar widget, without reopening the project. If `lidc` is missing, the notification says how to fix it.

## Settings

Open **Settings → Tools → LID**.

| Field | Default | Description |
|-------|---------|-------------|
| Language server path (`lid.serverPath`) | empty | Path to a `lid-lsp` binary. Changing it restarts the server in every open LID project, whether or not a file is open. **Initialize LID Project** uses the `lidc` in the same directory. |

The plugin looks for `lid-lsp` in this order:

1. `lid.serverPath`, when set.
2. The bundled binary, `<plugin>/server/lid-lsp-<target-triple>`, for example `lid-lsp-aarch64-apple-darwin`. The Marketplace plugin bundles all five [supported platforms](installation.md#supported-platforms); a release zip bundles one.
3. `lid-lsp` on `PATH`.

## When the server reloads

`lid-lsp` reloads the project when a file is saved and when a watched file changes on disk: `*.md`, the YAML files under `docs/arrows/`, YAML eval cases under an `evals` directory, `*.json`, and code files with any extension `lidc` counts as code. Changes on disk to other file types show up at the next save or other reload.

`lid-lsp` logs to stderr, with verbosity set by the `RUST_LOG` environment variable (default `info`). LSP4IJ's **Language Servers** tool window shows the server's log and traces.

## Build from source

Building the plugin needs JDK 21 and Node with npm. See [Development](contributing.md) for the steps, the bundled-server layout and the release signing secrets.
