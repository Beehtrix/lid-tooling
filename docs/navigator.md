# Intent Navigator

The Intent Navigator draws a project's segments as a graph. It shows each segment's status, how far its specs are
implemented, and what depends on what. You can also edit the project from it. VS Code, IntelliJ IDEA and Orca all host
the same page, so it looks and works the same in each.

![The Intent Navigator showing six segments: platform at the top, with child links to catalog and auth; both block checkout, which blocks notifications and payments. Nodes are coloured by status and labelled with implemented over total specs. checkout has a next note and payments a drift note, shown as coloured outlines.](assets/navigator.png)

## Open it

| Editor | How |
|--------|-----|
| VS Code | **LID: Show Intent Navigator** from the Command Palette |
| IntelliJ IDEA | The **LID Navigator** tool window, on the right |
| Orca | The **Intent Navigator** panel |

## Reading the graph

- **Colour** is the segment's status, from `UNMAPPED` (grey) to `OK` (green). The legend in the corner lists all nine
  statuses.
- **The count** under the name is implemented specs over all specs, such as `2/3`. A segment with no specs shows no
  count.
- **A solid arrow** means `blocks`: the segment at the tail must be done first. **A dashed line** links a parent to
  its children.
- **An outline** marks a segment with notes: orange for `drift` (the code and the design disagree) and coral
  for `next` (the next piece of work). Hover over a segment to read its status, counts and notes.

The toolbar filters the graph by status or by `taxonomy` cluster, and searches segments by name. **Fit** zooms to fit
the whole graph.

## Working with segments

Single-click
:   Opens the segment's details in a side panel: status, specs with their markers, what it blocks and is blocked by,
    its children, and its `next` and `drift` notes. Click a spec to open its line in the spec file.

Double-click
:   Opens the same panel in edit mode. Change the status, cycle a spec between open, implemented and deferred, edit
    `next` and `drift`, or remove a connection.

Right-click
:   Opens the segment's arrow doc, spec file, design doc or first decision doc (each only when the file exists), or
    copies the segment ID.

**+ Segment**
:   Adds a segment. The form fills in the spec prefix from the segment ID as you type; clear it to let the server derive
    it from the folder. The new segment gets its `index.yaml` entry, an arrow doc and its intent files. Files that
    already exist are not overwritten.

**+ Add spec**
:   In edit mode, appends a spec line to the segment's spec file. Enter its ID and text; the server rejects an ID
    that already exists, does not carry the segment's prefix, or belongs to another spec file whose prefix is a
    longer match.

## How edits are made

The page does not write files itself. Every edit goes to `lid-lsp`, the same language server that runs the checks, and
`lid-lsp` applies the same rules as `lidc` and the MCP tools:

- IDs, statuses and spec prefixes are validated. A rejected edit shows its reason in a banner above the graph, and
  nothing is written.
- `index.yaml` keeps its comments and formatting.
- Removing a `blocks` connection also removes the matching `blockedBy` entry on the other segment.

```mermaid
sequenceDiagram
  participant Page as Navigator page
  participant Host as Editor plugin
  participant LSP as lid-lsp
  participant Disk as Project files
  Page->>Host: lid.navigator.setSpecStatus { AUTH-003, implemented }
  Host->>LSP: workspace/executeCommand
  LSP->>LSP: validate
  LSP->>Disk: rewrite the spec line
  LSP-->>Host: { message }
  LSP->>LSP: reload, re-run the checks
  LSP-->>Host: lid/graphChanged
  Host-->>Page: graphChanged
  Page->>Host: lid/graph
  Host->>LSP: lid/graph
  LSP-->>Page: the new graph
```

The graph redraws whenever `lid-lsp` reloads the project: after an edit in the Navigator, when you save a file, and
when another tool changes a watched file, such as an agent working through `lid-mcp`. [Architecture](architecture.md)
describes the protocol.

## When the graph does not appear

The panel shows a message instead of the graph when:

- **The project does not load.** For example, `index.yaml` has a syntax error or a field of the wrong shape. The
  message is the load error; fix it and save. A bad value, such as an unknown status or a malformed `taxonomy`
  cluster, does not stop the load: the graph is drawn and the value is reported as a `schema` finding. If loading
  failed inside `lid-lsp` itself, the message says so and points at its log; the graph comes back with the next
  successful reload, for example when a file is saved.
- **`lid-lsp` is too old.** The Navigator needs a `lid-lsp` that advertises Navigator support (0.4 or later). In VS
  Code this usually means `lid.serverPath` points at an old binary; clear the setting to use the bundled one.
- **`lid-lsp` is not running.** In Orca, it is not on `PATH`. See [Orca](orca.md).
