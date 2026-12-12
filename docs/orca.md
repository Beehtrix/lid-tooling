# Orca

[Orca](https://github.com/stablyai/orca) runs coding agents side by side in git worktrees. This page covers installing the LID plugin for Orca, what it adds, and what does not work there. The plugin adds three things:

- the [`lid-mcp` server](mcp.md), offered to every agent Orca launches, so Claude Code, Codex and the others get the LID tools without per-agent configuration;
- an **Intent Navigator** panel: the arrow graph of the focused workspace, with the same editing as in the IDEs;
- a **status bar item** with the result of `lidc check`, and a **LID: Run lidc check** command.

The panel and the status item come from `lid-lsp`, which the plugin runs for the focused workspace.

```mermaid
flowchart LR
    orca[Orca] --> worker[LID plugin worker]
    worker --> lsp[lid-lsp]
    lsp --> nav[Navigator panel]
    lsp --> status[Status item]
    orca --> agents[Agents]
    agents --> mcp[lid-mcp]
```

## Install

Requires Orca 1.4.276 or later.

1. Install `lid-mcp`, `lid-lsp` and `lidc` and make sure all three are on `PATH`; see [Installation](installation.md#command-line-tools). `brew install lid-tooling` installs all three, as does `install.sh --mcp --lsp`.

    - Orca does not check that `lid-mcp` exists. With it missing, the server is still listed and agents fail to start it.
    - A missing `lid-lsp` shows as **LID: lid-lsp not found** in the status bar, and the panel says how to install it.
    - `lidc` is used only by the terminal the status item and the command open.

2. Install the plugin from a checkout:

    ```sh
    git clone https://github.com/EtaCassiopeia/lid-tooling
    orca plugin install "$PWD/lid-tooling/extensions/orca"
    ```

    Orca prints what the plugin adds and asks for, with an approval fingerprint. Re-run with `--approve <fingerprint>` to enable it. No build step is needed: the built plugin is committed under `extensions/orca/dist/`.

3. Check it: `orca mcp list` shows `lid`, **Settings → MCP servers** lists it under **From plugins**, and the **Intent Navigator** panel and the **LID** status item appear in a LID workspace.

!!! note
    `orca plugin install EtaCassiopeia/lid-tooling` does not work. Orca expects `orca-plugin.json` at the root of the repository it clones, and a tree URL is read as a branch name. Installing by id needs a catalog entry, which can point at a subdirectory.

The plugin has the same version as the rest of lid-tooling.

### What the plugin is allowed to do

The Navigator and the status item need code, so the plugin runs a worker: a Node process with your user account's access, like any `trusted-worker` plugin. It asks for four capabilities:

| Capability | Used for |
|------------|----------|
| `workspace:read` | Finding the focused workspace and its folder, and whether the `lidc check` terminal is still open |
| `workspace:write` | Opening a spec or arrow file in Orca's editor, and focusing the `lidc check` terminal |
| `terminal:send` | Opening a terminal that runs `lidc check`, and closing the one it opened before |
| `agent:read` | Re-running the check when an agent finishes a turn or stops to ask for input |

The worker runs `lid-lsp` in the workspace folder and watches `docs/arrows/index.yaml` and everything under `docs/intent/`. Edits made in the Navigator are carried out by `lid-lsp`, which writes `index.yaml` and spec files directly, as it does for VS Code and IntelliJ. The capabilities above do not cover those writes: a `trusted-worker` plugin already has your user account's file access.

## Intent Navigator

Open the **Intent Navigator** panel in a workspace that has `docs/arrows/index.yaml`. It is the same page as in VS Code and IntelliJ, with the same editing; [Intent Navigator](navigator.md) describes it. Clicking a document or a spec opens the file in Orca's editor.

The graph follows the focused workspace and redraws when `index.yaml` or anything under `docs/intent/` changes. A change to another arrow doc under `docs/arrows/` shows up at the next reload (see [Check status](#check-status)).

If `lid-lsp` is missing, is too old to serve the Navigator ("…; update lid-tooling."), or exits, the panel says so instead of drawing a graph. Reopening the panel starts it again.

Differences from VS Code:

- **Specs open at the top of their file.** Orca's `editor.open` takes no line number.
- **Local workspaces only.** For a workspace on an SSH host the panel says so instead of drawing a graph, because the worker reads files on the computer Orca runs on.

## Check status

The status item shows the result of the full check `lid-lsp` runs each time it loads the focused workspace, the same check as `lidc check`:

| Item | Meaning |
|------|---------|
| **LID** (green) | No findings |
| **LID: 2 errors, 1 warning** | Finding counts by severity |
| **LID: lid-lsp not found** | `lid-lsp` is not on the `PATH` Orca was started with |
| **LID: lid-lsp too old** | The `lid-lsp` on `PATH` does not serve the Navigator; update lid-tooling |
| **LID: check failed** | The project does not load, or `lid-lsp` could not start or exited; the tooltip says why |

The check re-runs (the plugin tells `lid-lsp` to reload) when:

- a file is saved in Orca's editor;
- an agent in a terminal finishes a tool call;
- any agent, terminal or chat, finishes a turn or stops to ask for input, in any workspace: an agent in another worktree of the same repository can change files this one shares;
- a watched LID file changes;
- you switch workspace.

Changes made outside Orca, in another editor or by `git checkout`, show up at the next of these, or when you press the item. Saves are never held up or altered by it. The item is hidden in workspaces that are not LID projects, and after you switch to another LID workspace until that workspace's check has run.

Pressing the item, or running **LID: Run lidc check** from the command palette, opens a terminal running `lidc check`, which lists the findings, and focuses it. Doing it again in the same workspace closes the `lidc check` terminal the plugin opened there before, so there is one such tab per workspace. A terminal you opened yourself is never closed. After Orca restarts the plugin, the next press opens a new tab without closing the old one.

## What works

| Feature | In Orca |
|---------|---------|
| `lid-mcp` tools for agents | Yes: every tool, for every agent Orca launches |
| Intent Navigator | Yes, with editing |
| `lidc check` result | Status bar item; details in a terminal |
| Diagnostics, hover, go-to-definition, references, rename, completion | No |
| Highlighting of `@spec` citations and EARS spec lines | No |

Why the gaps:

- **Language features.** Orca's plugin manifest has no language-server contribution point, so `lid-lsp` cannot be attached to its editor: the plugin runs it only for the Navigator and the status item. Findings therefore appear as a count, not as squiggles in the file.
- **Highlighting.** The VS Code grammars are injections into Markdown and source files. Orca registers a whole language per grammar, chosen by file suffix, and files it opens as Markdown, TypeScript, JavaScript, JSON, CSS or HTML keep Orca's own language whatever a plugin claims.

In Orca most edits are made by agents, and they get the full checker through MCP: an agent can run `lid_check` after a change and fix what it reports. `lid_check` reads the files as they are on disk, including edits the agent made with its own tools.

## Develop

The panel is the shared Navigator page in `extensions/navigator-ui`, the one VS Code and IntelliJ host. `extensions/orca/src/` holds the worker (`core.ts`; `server.ts` and `rpc.ts`, a small LSP client for `lid-lsp`) and the panel's bridge script (`panel/`), which hands the page's messages to the worker. The plugin has its own build toolchain.

```sh
cd extensions/orca
npm ci                                   # once: esbuild, TypeScript
npm run build                            # builds ../navigator-ui, then writes dist/; commit the result
npm test                                 # orca plugin test: the worker against Orca's mock host
npm run typecheck
orca plugin validate .                   # manifest check
orca plugin dev load .                   # load the folder into a running Orca
orca plugin shot local.lid --panel navigator --out navigator.png
```

`dist/` (`worker.mjs`, `panel.html`, `navigator.js`, `bridge.js`) is committed so that installing needs no build. Any change under `extensions/orca/src/` or under `extensions/navigator-ui/src/` needs `npm run build`; CI rebuilds and fails when `dist/` differs.

CI also runs the tests, the type check and `orca plugin validate` with the CLI from a pinned Orca release (`ORCA_VERSION` in `.github/workflows/ci.yml`). Bump the version and its checksum together when the manifest starts using a newer field.
