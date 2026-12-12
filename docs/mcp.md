# MCP server

`lid-mcp` is a Model Context Protocol server for LID projects. AI coding agents use its tools to read segments and specs, run the checks, and make edits that keep `index.yaml` and the spec files consistent. This page covers setting it up in an MCP client and what each tool does.

`lid-mcp` speaks MCP over stdio. It has no command-line flags; the client starts it as a subprocess. Install it with Homebrew, `install.sh --mcp` or Cargo (see [Installation](installation.md)).

## Configuration

Each client registers the server under a name (here `lid`) with the command `lid-mcp`. If `lid-mcp` is not on the `PATH` the client sees, use its absolute path.

=== "Claude Code"

    Add `.mcp.json` at the project root:

    ```json
    {
      "mcpServers": {
        "lid": { "type": "stdio", "command": "lid-mcp" }
      }
    }
    ```

    Or run `claude mcp add lid -- lid-mcp`.

=== "Claude Desktop"

    Edit `~/Library/Application Support/Claude/claude_desktop_config.json` on macOS, or `%APPDATA%\Claude\claude_desktop_config.json` on Windows:

    ```json
    {
      "mcpServers": {
        "lid": { "command": "lid-mcp" }
      }
    }
    ```

=== "VS Code (Copilot)"

    Add `.vscode/mcp.json` at the project root. VS Code uses a `servers` key here, not `mcpServers`:

    ```json
    {
      "servers": {
        "lid": { "type": "stdio", "command": "lid-mcp" }
      }
    }
    ```

    For all workspaces, put the same entry in the user configuration (command **MCP: Open User Configuration**).

=== "Cursor"

    Add `.cursor/mcp.json` at the project root, or `~/.cursor/mcp.json` for all projects. The project file takes precedence.

    ```json
    {
      "mcpServers": {
        "lid": { "command": "lid-mcp", "args": [] }
      }
    }
    ```

=== "Windsurf"

    Edit `~/.codeium/windsurf/mcp_config.json`:

    ```json
    {
      "mcpServers": {
        "lid": { "command": "lid-mcp", "args": [] }
      }
    }
    ```

=== "Orca"

    No configuration: the [Orca plugin](orca.md) contributes `lid-mcp` to Orca's agents.

## How projects are found

Every tool except `lid_init` and `lid_discover` takes `project_root`: the project root (the directory that holds `docs/`) or any directory inside it. The project is discovered from there by walking up to the nearest `docs/arrows/index.yaml`, as `lid_discover` does.

- `lid_discover` takes any path at or below the root, finds the nearest `docs/arrows/index.yaml` above it, loads the project and returns the canonical `root`. Calling it first is recommended: it confirms the project loads and gives you the exact `root` to pass to the other tools.
- It is not required. Every tool discovers and loads the project from `project_root` itself.
- One server can work on several projects; each call names its root.

Every call reads the project from disk, so edits made outside `lid-mcp` (by the agent's own file tools, an editor or `git checkout`) are seen by the next call. If the project no longer loads, for example because `index.yaml` has a syntax error, the read tools return that error. The write tools report it in `rediscover_error` after the write. Only structural errors stop the load (YAML that does not parse, a field of the wrong shape, an unsupported `schema_version`). An `index.yaml` with a bad value, such as an unknown segment status or a malformed taxonomy cluster, still loads, and `lid_check` reports the value as a `schema` finding.

The server's instructions to the client say the same: every tool takes `project_root`, any directory inside the project; the project is read from disk on each call; `lid_discover` returns the canonical root; and failed calls set `isError`.

## Tools

`lid-mcp` has 22 tools. Results are JSON text, except `lid_read_file` and `lid_get_decision`, which return the file's contents. Every `file` and `path` in a result is relative to the project root and `/`-separated, as `lidc` gives it. A failed call returns a result with `isError` set and the text `error: <message>`, naming the problem, such as an unknown segment or a duplicate spec ID. `not a LID repository` means no `docs/arrows/index.yaml` was found at or above `project_root`; `invalid index` means one was found but the project does not load from it, and gives the load error to fix.

The write tools (`lid_add_segment`, `lid_update_segment`, `lid_add_spec`, `lid_update_spec_status`, `lid_update_spec_text`, and `lid_append_to_design_doc`) return `{action, rediscover_error}`: what was done, and why the project no longer loads after the write, or `null`. `lid_fix` returns `{applied, fixes}` instead, with `rediscover_error` added only when `apply` wrote a fix and the project no longer loads. `lid_add_spec` adds `warning` when the ID is below the file's `next:` (see below).

### File safety

- `lid_read_file` and `lid_get_decision` take a `path` relative to the project root. Absolute paths and `..` are refused, as is any path through a hidden file or directory (`.env`, `.git/config`), and a path that resolves outside the root through a symlink.
- Every write checks its target first and refuses one that resolves outside the root, or to a hidden file or a path under a hidden directory (a design doc or specs file that is a link to `.env`), so a write does not follow a symlink out of the project or turn a hidden file into a visible copy.

### Project

| Tool | Parameters | Does |
|---|---|---|
| `lid_init` | `path`, `segment` (default `core`; lowercase letters, digits and hyphens), `spec_prefix?` | Scaffolds a project at `path`, the same files as [`lidc init`](cli.md) including `AGENTS.md` and `CLAUDE.md`. Fails if `docs/arrows/index.yaml` already exists there. Any other scaffold file that already exists is left as it is and listed in `files_kept`. Returns `{root, segment, files_created, files_kept}`. |
| `lid_discover` | `path` | Finds the project at or above `path`. Returns `{root, schema_version, segment_count}`. |
| `lid_status` | `project_root` | Segments with their statuses, and spec counts. Returns `{root, schema_version, total_segments, segments, total_specs, open_specs, implemented_specs, deferred_specs}`, each segment `{id, status}`. |
| `lid_check` | `project_root`, `checks?` (array of kebab-case check IDs, such as `reverse-orphan`), `baseline?`, `base?`, `results?` | Runs the [checks](checks.md): the project's `settings.checks` when `checks` is absent, else all of them except the [opt-in checks](checks.md#opt-in-checks), plus any listed in `settings.enable`. Returns `{root, total, errors, warnings, infos, findings}`, where `root` is the discovered project root and `total` counts every finding. Each finding has `id`, `check`, `severity`, `category` and `message` and, when present, `location` (`{path, line?}`), `spec`, `remediation` and `related` (other locations, each `{path, line?}`). Paths are relative to `root` and `/`-separated; `id` is the stable finding ID [`lidc check --json`](cli.md#json-output) gives the same finding. An unknown check ID fails the call, as it does for `lidc check --only`. With `baseline` (default `settings.baseline`; `""` for none), a root-relative file as `lidc check --write-baseline` writes it (and subject to the [file safety](#file-safety) rules), the findings it records are left out of `findings` and the counts, and `baseline: {path, baselined, resolved}` says how many. With `base` (default `settings.base`, unless `checks` leaves out `lost-links`; `""` for none), a git revision such as `main`, the project is also compared with itself at that revision, as [`lidc check --base`](cli.md#guarding-against-lost-links) does, and [`lost-links`](checks.md#lost-links) warnings are added; a revision that does not name a commit fails the call. With `results` (default `settings.results`, unless `checks` leaves out `proven-coverage`; `[]` for none), an array of JUnit XML paths or globs (`*`, `**`) relative to the project root and subject to the [file safety](#file-safety) rules, the test cases they record are joined to each `[x]` spec's test citations, as [`lidc check --results`](cli.md#proving-coverage-with-test-results) does, and [`proven-coverage`](checks.md#proven-coverage) findings are added; a pattern that matches no file, or a file that is not JUnit XML, fails the call. |

### Read

| Tool | Parameters | Does |
|---|---|---|
| `lid_list_segments` | `project_root` | Every segment in `index.yaml`, as `{id, status, next?, drift?, blocks, blocked_by, children, detail}`. |
| `lid_get_segment` | `project_root`, `segment_id` | One segment: the `lid_list_segments` fields, plus `specs` (`{id, status, text}` for each spec in the segment's own `<segment>-specs.md`) and, when it has any, `decision_docs` (`{path, title}`). |
| `lid_list_specs` | `project_root`, `segment_id?`, `status?`, `prefix?`, `ids?`, `include_text?` (default `true`) | Spec lines with `{id, status, file, line, prefix?, text?}`. `segment_id` selects the segment's specs file, and one with no specs file is an error; `prefix` matches the whole ID prefix (`TASK` is not `TASK-TRACKER`); `ids` must all be defined. The same query as `lidc specs`. |
| `lid_impact` | `project_root`, `files`, `transitive?` | Maps changed files to the specs they cite or define, their segments and the dependent segments, as `lidc impact` does. Returns `{files, specs, segments, dependents, unmapped}`. |
| `lid_find_spec_references` | `project_root`, `spec_id` | Every citation of the spec (`@spec` comments and `spec_ids` entries in JSON files). Returns `{id, defined, citations}`, each citation `{file, line, kind}`; `defined` is `false` when no spec file defines the ID. The ID is matched case-insensitively; an invalid spec ID is an error. The same answer as `lidc refs` gives for the ID. |
| `lid_search` | `project_root`, `query` | Case-insensitive substring search over segment IDs, spec IDs and spec text. Each hit is `{kind: "Segment", id, status}` or `{kind: "Spec", id, status, text, file}`. |
| `lid_read_file` | `project_root`, `path` | Contents of a file in the project. `path` is relative to the root; see [File safety](#file-safety) for what is refused. |

### Write

| Tool | Parameters | Does |
|---|---|---|
| `lid_add_segment` | `project_root`, `segment_id`, `status` (such as `UNMAPPED` or `MAPPED`), `detail`, `blocks?`, `children?`, `parent?`, `spec_prefix?` | Adds a segment to `index.yaml` and scaffolds its arrow doc and intent folder. `detail` is relative to `docs/arrows/`. Adds the segment to its parent's `children` and sets `parent` on each listed child. Fails if the segment exists. |
| `lid_update_segment` | `project_root`, `segment_id`, `status?`, `next?`, `drift?`, `blocks?`, `children?`, `parent?` | Changes only the fields given. An empty string or empty list clears the field. Changing `parent` also moves the segment from the old parent's `children` to the new one's; changing `children` sets or clears each added or removed child's `parent`. An unknown `parent` or child, a segment that is its own parent or child, or a child that is also the parent is an error. |
| `lid_add_spec` | `project_root`, `segment_id`, `spec_id`, `text`, `section?` | Adds an open `- [ ]` spec line to the segment's spec file: after the last spec under the `section` heading when given, else at the end. Creates the file if needed (in a schema-1 project, fails instead). Fails if the ID already exists, if the segment is not in `index.yaml`, or if the ID does not use the file's effective prefix, the one `lid_next_spec_id` uses (its declared `prefix:`, else its design doc's, else its folder's; in the flat layout with none of these, its existing IDs'). An ID below the file's `next:` is added, to fill a gap on purpose, with a `warning` that it may be a deleted spec's ID. |
| `lid_next_spec_id` | `project_root`, `segment_id` | Returns `{spec_id, file}`: the next free ID for the segment's specs file. It is one past the highest number of the file's prefix used anywhere in the project, and never below the file's `next:` frontmatter. A `next:` that is not a whole number is an error. |
| `lid_update_spec_status` | `project_root`, `spec_id`, `status` (`open`, `implemented` or `deferred`) | Rewrites the spec line's marker. The file is replaced atomically. |
| `lid_update_spec_text` | `project_root`, `spec_id`, `new_text` | Replaces the requirement text, keeping the ID and marker. |
| `lid_append_to_design_doc` | `project_root`, `segment_id`, `content` | Appends Markdown to the segment's existing `<segment>-design.md`, after a blank line, wherever it sits under `docs/intent/`. In a schema-1 project, appends to the design doc the segment's arrow doc lists under `### LLD`, else `docs/llds/<segment>.md`. When there is none, creates it with a stub header where `lidc init` would (`docs/intent/[<parent>/]<segment>/`); a schema-1 project refuses this. A new doc ends with the empty `## Decisions & Alternatives` table. The content is appended as given, so start it with its own `##` heading: without one it joins the doc's last section, and a table there is read as decision rows. Fails, writing nothing, if the segment has more than one design doc or `segment_id` is not a valid segment name. |
| `lid_fix` | `project_root`, `checks?` (default `settings.checks`), `apply?` (default `false`) | Lists the spec-marker fixes for current findings, as [`lidc fix`](cli.md#lidc-fix) does: an open or deferred spec cited from code or tests is marked implemented, and an implemented spec nothing cites is marked open. Writes them only when `apply` is `true`. Returns `{applied, fixes, rediscover_error?}`, each fix `{check, spec, path, line, from, to, title}`. If a fix cannot be written, the call stops there and fails, naming that fix and the fixes already written (which stay written), and saying if the project no longer loads after them. |
| `lid_stamp` | `project_root`, `ids?` (default every implemented spec a test cites), `verdict?` (default `ok`) | Records that the specs were reviewed against the tests citing them, as [`lidc stamp`](cli.md#lidc-stamp) does: writes each spec's hash and the verdict to `docs/arrows/stamps.yaml`, keeping other entries, for the [`staleness`](checks.md#staleness) check. Fails, writing nothing, for an ID that is not defined or not implemented, or when the stamps file changed while it ran. Returns `{path, stamped, rediscover_error}`, each entry `{id, hash, verdict}`. |

### Decisions

| Tool | Parameters | Does |
|---|---|---|
| `lid_list_decisions` | `project_root`, `scope_filter?` (`project` or `node`) | Decision documents in `docs/decisions/` (project) and `docs/intent/<node>/decisions/` (node), each `{path, scope, title}`, where `scope` is `{kind: "project"}` or `{kind: "node", segment}`. |
| `lid_get_decision` | `project_root`, `path` | Full text of one decision document. `path` is relative to the root, such as `docs/decisions/0001-postgres.md`; see [File safety](#file-safety) for what is refused. |

### Spec prefixes for new segments

`lid_init` and `lid_add_segment` take an optional `spec_prefix`. Without it the prefix follows the path-coherent convention: a top-level segment `auth` gets `AUTH`, and a segment with a parent gets `PARENT-SEGMENT`, using the immediate parent only.

For example, adding `gateway` with `parent: payment` (where `payment` is itself a child of `checkout`) creates `docs/intent/payment/gateway/` with `prefix: PAYMENT-GATEWAY`. The grandparent is not part of the prefix or the path.

## Resources

Each check's explanation (what it guards, its severity and how to fix its findings) is a resource, `lid://checks/<id>` (for example `lid://checks/reverse-orphan`), listed by `resources/list`. It carries the same summary and details `lidc explain <id>` prints, as Markdown.

## Example agent workflow

An agent adding a requirement to the `auth` segment and implementing it might call:

```text
lid_discover            {"path": "/home/me/shop"}
                        → {"root": "/home/me/shop", "schema_version": 2, "segment_count": 3}

lid_get_segment         {"project_root": "/home/me/shop", "segment_id": "auth"}

lid_read_file           {"project_root": "/home/me/shop",
                         "path": "docs/intent/auth/auth-design.md"}

lid_add_spec            {"project_root": "/home/me/shop", "segment_id": "auth",
                         "spec_id": "AUTH-004",
                         "text": "When a user fails to log in 5 times in 10 minutes, the system shall lock the account for 15 minutes."}

  … write the code and a test that cites `@spec AUTH-004` …

lid_update_spec_status  {"project_root": "/home/me/shop", "spec_id": "AUTH-004",
                         "status": "implemented"}

lid_find_spec_references {"project_root": "/home/me/shop", "spec_id": "AUTH-004"}

lid_check               {"project_root": "/home/me/shop"}
```

The code and test edits are made with the agent's own file tools. `lid_find_spec_references` and `lid_check` read the project as it is on disk, so they see those edits.

## Logging

`lid-mcp` logs to stderr, so its stdout stays free for the protocol. Set `RUST_LOG` to control the level; without it only errors are logged. Most clients accept an `env` block:

```json
{
  "mcpServers": {
    "lid": {
      "type": "stdio",
      "command": "lid-mcp",
      "env": { "RUST_LOG": "debug" }
    }
  }
}
```
