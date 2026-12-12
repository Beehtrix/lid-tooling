# LID Intent Navigator page

The Intent Navigator's page, built once and hosted by every editor plugin. It
draws the graph `lid-lsp` returns for `lid/graph` and sends every edit to the
server as `workspace/executeCommand`. The host only relays messages, so it
knows nothing about the Navigator's operations.

```sh
npm ci
npm run build   # tsc --noEmit, then esbuild → dist/navigator.js
```

`dist/navigator.js` is a single IIFE with Cytoscape, dagre and the CSS inlined.
It injects its own `<style>` and renders its DOM into `document.body`, so a host
serves only a shell:

```html
<body data-root="file:///path/to/project">
  <script src="navigator.js"></script>
</body>
```

`data-root` (optional) is the project root as a file URI. The page passes it as
`lid/graph`'s `root`, which the server uses to find the project when it has none
loaded yet.

`src/protocol.ts` declares the graph and the envelope below.

## Bridge

Page to host:

| Message | Host does |
|---|---|
| `{ type: "ready" }` | Checks that the server advertises `capabilities.experimental.lidNavigator.version == 1`. If so it posts `graphChanged`, else `serverUnavailable`. |
| `{ type: "lsp", id, method, params }` | Sends the request to `lid-lsp` and answers with `lspResult` or `lspError` carrying the same `id`. Only `lid/graph` and `workspace/executeCommand` are allowed; anything else is answered with `lspError`. |
| `{ type: "openFile", path, line? }` | Opens the absolute `path` in an editor, at the 1-based `line` if given. |

Host to page:

| Message | Meaning |
|---|---|
| `{ type: "lspResult", id, result }` | The response to request `id`. |
| `{ type: "lspError", id, message }` | Request `id` failed: a JSON-RPC error (its message is shown to the user), or the server is not running. |
| `{ type: "graphChanged" }` | Re-request `lid/graph`. Sent after `ready` and for every `lid/graphChanged` notification from the server. |
| `{ type: "serverUnavailable", message }` | No Navigator-capable server: the page shows `message` in place of the graph. |

Every host delivers its messages as `message` events on `window`
(`event.data` is the message).

The page sends `lid/graph` with `{ root? }` (always an object) and each edit as
`{ command: "lid.navigator.<name>", arguments: [ { … } ] }`. A command's
`{ message }` shows in the panel's banner, and the page re-requests the graph
after every command.

## Hosts

- **VS Code** (`extensions/vscode/src/navigator.ts`). The page finds
  `acquireVsCodeApi` and posts through it. The host forwards `lsp` messages
  with the running `LanguageClient`'s `sendRequest`, and its `lid/graphChanged`
  notification handler posts `graphChanged`. `build:webview` builds this
  package and copies `dist/navigator.js` to `media/navigator.js`.
- **IntelliJ** (`extensions/intellij/.../navigator/LidNavigatorPanel.kt`). The
  shell defines `window.__lidPostMessage` (a `JBCefJSQuery` call) and inlines
  the bundle. The panel forwards `lsp` messages to the LSP4IJ server
  (`lid/graph` through `LidLanguageServerApi`, commands through
  `workspaceService.executeCommand`) and dispatches replies as
  `MessageEvent`s. Gradle's `buildNavigatorUi` task builds this package, and
  `processResources` ships `dist/navigator.js` as `navigator/navigator.js`.
- **Orca** (`extensions/orca/src/core.ts`). The panel loads
  `dist/bridge.js` (`src/panel/bridge.ts`) before the bundle. It defines
  `window.__lidPostMessage`, which hands each envelope to the plugin's worker
  as a `navigator.bridge` request, and dispatches the answer as a
  `MessageEvent`. The worker runs `lid-lsp` over stdio and forwards `lsp`
  messages to it. `lid/graphChanged` becomes a `graphChanged` post on the
  plugin's `navigator.changed` event, which the bridge also dispatches. The
  plugin's `npm run build` builds this package and copies `dist/navigator.js`
  into `extensions/orca/dist/`.

Any other host works the same way: define `window.__lidPostMessage` before the
bundle loads, and post the replies to `window`.

## Tests

The page has no unit tests of its own; the Orca bridge is tested in
`extensions/orca/src/panel/bridge.test.ts`. The VS Code UI suite
(`extensions/vscode/e2e/ui/navigator.ui.ts`) drives it in a real VS Code, and
reads the Cytoscape core from `window.__lidCy`; the IntelliJ UI suite
(`extensions/intellij/src/uiTest/.../NavigatorTest.kt`) drives it in a real
IntelliJ IDEA over Chrome DevTools and reads `window.cy`. Those globals exist
only in a build made with `LID_NAVIGATOR_TEST_HOOKS=1`, which both suites' runners
set; every other build leaves them out, and `build.mjs` fails if one does not.
