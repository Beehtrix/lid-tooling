// src/main.ts
import { spawn } from "node:child_process";
import * as fs from "node:fs";
import * as path2 from "node:path";

// src/core.ts
import * as path from "node:path";
import { pathToFileURL as pathToFileURL2 } from "node:url";

// src/check.ts
var PRESS = "Press to run lidc check in a terminal.";
function plural(count2, noun) {
  return `${count2} ${noun}${count2 === 1 ? "" : "s"}`;
}
function failed(tooltip) {
  return { text: "LID: check failed", icon: "warning", tone: "warning", tooltip };
}
function count(value) {
  if (typeof value !== "number" || !Number.isInteger(value) || value < 0) {
    throw new Error("a count is not a non-negative integer");
  }
  return value;
}
function readSummary(value) {
  if (value === null || typeof value !== "object") throw new Error("not an object");
  const fields = value;
  switch (fields.status) {
    case "checked":
      return { status: "checked", errors: count(fields.errors), warnings: count(fields.warnings) };
    case "loadError":
      return { status: "loadError", message: typeof fields.message === "string" ? fields.message : void 0 };
    case "noProject":
      return { status: "noProject" };
    default:
      throw new Error("unknown status");
  }
}
function statusItem(input) {
  switch (input.kind) {
    case "missing":
      return {
        text: "LID: lid-lsp not found",
        icon: "warning",
        tone: "warning",
        tooltip: "Install lid-lsp and make sure it is on PATH, then restart Orca."
      };
    case "unsupported":
      return {
        text: "LID: lid-lsp too old",
        icon: "warning",
        tone: "warning",
        tooltip: "This lid-lsp does not support the Navigator; update lid-tooling."
      };
    case "failed":
      return failed(input.message);
    case "summary":
      break;
  }
  let summary;
  try {
    summary = readSummary(input.summary);
  } catch {
    return failed("lid-lsp sent a check summary this plugin cannot read.");
  }
  if (summary.status === "noProject") return void 0;
  if (summary.status === "loadError") return failed(summary.message ?? "lid-lsp could not load the project.");
  const { errors, warnings } = summary;
  if (errors > 0) {
    const text = warnings > 0 ? `LID: ${plural(errors, "error")}, ${plural(warnings, "warning")}` : `LID: ${plural(errors, "error")}`;
    return { text, icon: "error", tone: "danger", tooltip: PRESS };
  }
  if (warnings > 0) {
    return { text: `LID: ${plural(warnings, "warning")}`, icon: "warning", tone: "warning", tooltip: PRESS };
  }
  return { text: "LID", icon: "check", tone: "success", tooltip: "lidc check: no findings." };
}

// src/server.ts
import { pathToFileURL } from "node:url";

// src/rpc.ts
var RpcError = class extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
  code;
};
var METHOD_NOT_FOUND = -32601;
var INTERNAL_ERROR = -32603;
var HEADER_END = Buffer.from("\r\n\r\n");
function frame(message) {
  const body = Buffer.from(JSON.stringify(message), "utf8");
  return Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r
\r
`, "ascii"), body]);
}
function connect(input, output, closedReason) {
  let buffer = Buffer.alloc(0);
  let nextId = 1;
  let closed = false;
  const pending = /* @__PURE__ */ new Map();
  let requestHandler = (method) => {
    throw new RpcError(METHOD_NOT_FOUND, `Unhandled method ${method}`);
  };
  const notificationHandlers = [];
  const closeHandlers = [];
  function send(message) {
    if (closed) return;
    output.write(frame({ jsonrpc: "2.0", ...message }));
  }
  function close() {
    if (closed) return;
    closed = true;
    input.off("data", onData);
    const error = new Error(closedReason());
    for (const waiting of pending.values()) waiting.reject(error);
    pending.clear();
    for (const handler of closeHandlers) handler();
  }
  function answer(id, method, params) {
    const fail = (error) => {
      const code = error instanceof RpcError ? error.code : INTERNAL_ERROR;
      send({ id, error: { code, message: error instanceof Error ? error.message : String(error) } });
    };
    let result;
    try {
      result = requestHandler(method, params);
    } catch (error) {
      fail(error);
      return;
    }
    Promise.resolve(result).then((value) => send({ id, result: value ?? null }), fail);
  }
  function dispatch(message) {
    if (typeof message.method === "string") {
      if (message.id !== void 0) answer(message.id, message.method, message.params);
      else for (const handler of notificationHandlers) handler(message.method, message.params);
      return;
    }
    if (typeof message.id !== "number") return;
    const waiting = pending.get(message.id);
    if (waiting === void 0) return;
    pending.delete(message.id);
    if (message.error !== void 0) {
      const code = typeof message.error.code === "number" ? message.error.code : INTERNAL_ERROR;
      const text = typeof message.error.message === "string" ? message.error.message : "Request failed.";
      waiting.reject(new RpcError(code, text));
    } else {
      waiting.resolve(message.result);
    }
  }
  function onData(chunk) {
    buffer = Buffer.concat([buffer, typeof chunk === "string" ? Buffer.from(chunk, "utf8") : chunk]);
    for (; ; ) {
      const headerEnd = buffer.indexOf(HEADER_END);
      if (headerEnd < 0) return;
      const header = buffer.subarray(0, headerEnd).toString("ascii");
      const length = /(?:^|\r\n)Content-Length: *(\d+)/i.exec(header)?.[1];
      if (length === void 0) {
        close();
        return;
      }
      const start = headerEnd + HEADER_END.length;
      const end = start + Number(length);
      if (buffer.length < end) return;
      const body = buffer.subarray(start, end).toString("utf8");
      buffer = buffer.subarray(end);
      let message;
      try {
        message = JSON.parse(body);
      } catch {
        close();
        return;
      }
      if (message !== null && typeof message === "object") dispatch(message);
    }
  }
  input.on("data", onData);
  input.on("end", close);
  input.on("close", close);
  input.on("error", close);
  return {
    request: (method, params) => {
      if (closed) return Promise.reject(new Error(closedReason()));
      const id = nextId++;
      return new Promise((resolve2, reject) => {
        pending.set(id, { resolve: resolve2, reject });
        send(params === void 0 ? { id, method } : { id, method, params });
      });
    },
    notify: (method, params) => {
      send(params === void 0 ? { method } : { method, params });
    },
    onRequest: (handler) => {
      requestHandler = handler;
    },
    onNotification: (handler) => {
      notificationHandlers.push(handler);
    },
    onClose: (handler) => {
      closeHandlers.push(handler);
    },
    get closed() {
      return closed;
    },
    close
  };
}

// src/server.ts
var NAVIGATOR_PROTOCOL_VERSION = 1;
function supportsNavigator(capabilities) {
  const experimental = capabilities?.experimental;
  return experimental?.lidNavigator?.version === NAVIGATOR_PROTOCOL_VERSION;
}
function withTimeout(promise, ms, message) {
  return new Promise((resolve2, reject) => {
    const timer = setTimeout(() => reject(new Error(message)), ms);
    promise.then(
      (value) => {
        clearTimeout(timer);
        resolve2(value);
      },
      (error) => {
        clearTimeout(timer);
        reject(error);
      }
    );
  });
}
async function connectServer(fromServer, toServer, root, options = {}) {
  const exitMessage = () => options.exitMessage?.() ?? "lid-lsp exited.";
  const rpc = connect(fromServer, toServer, exitMessage);
  let disposing = false;
  const closeHandlers = [];
  rpc.onClose(() => {
    if (disposing) return;
    const message = exitMessage();
    for (const handler of closeHandlers) handler(message);
  });
  rpc.onRequest((method) => {
    if (method === "client/registerCapability") return null;
    throw new RpcError(METHOD_NOT_FOUND, `Unhandled method ${method}`);
  });
  const uri = pathToFileURL(root).href;
  const name = root.split(/[\\/]/).filter(Boolean).at(-1) ?? root;
  let result;
  try {
    result = await withTimeout(
      rpc.request("initialize", {
        processId: process.pid,
        rootUri: uri,
        workspaceFolders: [{ uri, name }],
        capabilities: {},
        initializationOptions: { checkSummary: true }
      }),
      options.initializeTimeoutMs ?? 1e4,
      "lid-lsp did not answer initialize."
    );
  } catch (error) {
    disposing = true;
    rpc.close();
    toServer.end();
    throw error;
  }
  rpc.notify("initialized", {});
  return {
    capabilities: typeof result === "object" && result !== null ? result.capabilities : void 0,
    request: (method, params) => rpc.request(method, params),
    notify: (method, params) => rpc.notify(method, params),
    onNotification: (handler) => rpc.onNotification(handler),
    onClose: (handler) => {
      if (rpc.closed && !disposing) queueMicrotask(() => handler(exitMessage()));
      else closeHandlers.push(handler);
    },
    dispose: async () => {
      if (disposing) return;
      disposing = true;
      if (!rpc.closed) {
        try {
          await withTimeout(rpc.request("shutdown"), options.shutdownTimeoutMs ?? 2e3, "shutdown");
        } catch {
        }
        rpc.notify("exit");
      }
      rpc.close();
      toServer.end();
    }
  };
}

// src/core.ts
var STATUS_ID = "lid-check";
var MISSING_MESSAGE = "lid-lsp is not on PATH. Install it (brew install lid-tooling, or install.sh --lsp) and restart Orca.";
var UNSUPPORTED_MESSAGE = "This lid-lsp does not support the Navigator; update lid-tooling.";
function reason(error) {
  return error instanceof Error ? error.message : String(error);
}
function refuse(message) {
  return Object.assign(new Error(message), { code: "invalid_params" });
}
function isRecord(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function allowed(method, params) {
  if (method === "lid/graph") return isRecord(params);
  if (method === "workspace/executeCommand") {
    return isRecord(params) && typeof params.command === "string" && Array.isArray(params.arguments);
  }
  return false;
}
function insideWorkspace(root, file) {
  const relative2 = path.relative(root, path.resolve(root, file));
  const outside = relative2 === ".." || relative2.startsWith(`..${path.sep}`) || path.isAbsolute(relative2);
  if (relative2 === "" || outside) return void 0;
  return relative2.split(path.sep).join("/");
}
function activateWith(orca, deps2) {
  let watching;
  let session;
  let statusRoot;
  let newestSync = 0;
  let stopped = false;
  const timers = /* @__PURE__ */ new Set();
  const log = (error) => orca.log(`LID: ${reason(error)}`);
  function debounced(action) {
    let timer;
    return () => {
      if (stopped) return;
      if (timer !== void 0) {
        clearTimeout(timer);
        timers.delete(timer);
      }
      timer = setTimeout(() => {
        timers.delete(timer);
        timer = void 0;
        action().catch(log);
      }, deps2.debounceMs);
      timers.add(timer);
    };
  }
  async function resolve2() {
    const context = await orca.host.call("workspace.readContext", {});
    if (context === null || context.workspaceId === void 0) {
      return { ok: false, notice: "Open a workspace to see its intent graph." };
    }
    const { workspaces } = await orca.host.call("workspace.list", {});
    const listed = workspaces.find((workspace) => workspace.id === context.workspaceId);
    if (listed === void 0) {
      return { ok: false, notice: "Orca does not list the focused workspace, so its folder is unknown." };
    }
    if (listed.hostId !== null && listed.hostId !== "local") {
      return {
        ok: false,
        notice: `${listed.name} is on ${listed.hostId}. The LID plugin reads files on this computer only.`
      };
    }
    if (!deps2.hasIndex(listed.path)) {
      return {
        ok: false,
        notice: `${listed.name} has no docs/arrows/index.yaml. Run \`lidc init\` to start a LID project.`
      };
    }
    return { ok: true, workspace: { workspaceId: context.workspaceId, root: listed.path } };
  }
  function watch3(root) {
    if (watching?.root === root) return;
    watching?.dispose();
    watching = void 0;
    if (root === void 0 || stopped) return;
    const onLost = () => {
      if (watching?.root !== root) return;
      watching.dispose();
      watching = void 0;
      orca.log(`LID: stopped watching ${root}; the view refreshes when it is next opened.`);
    };
    try {
      watching = { root, dispose: deps2.watch(root, scheduleReload, onLost).dispose };
    } catch (error) {
      orca.log(`LID: cannot watch ${root}: ${reason(error)}`);
    }
  }
  async function showStatus(input) {
    if (stopped) return;
    const item = input === void 0 ? void 0 : statusItem(input);
    await orca.host.call(
      "statusBar.update",
      item === void 0 ? { id: STATUS_ID, visible: false } : { id: STATUS_ID, visible: true, ...item }
    );
  }
  function tellPage(message) {
    if (!stopped) orca.panels.post("navigator.changed", message);
  }
  function stopSession() {
    const current = session;
    session = void 0;
    if (current === void 0) return;
    current.stopped = true;
    if (current.settled?.ok === true) current.settled.server.dispose().catch(log);
  }
  async function start(mine) {
    let result;
    try {
      result = await deps2.startServer(mine.root);
    } catch (error) {
      result = { kind: "failed", message: reason(error) };
    }
    if (mine.stopped || stopped) {
      if (result.kind === "started") result.server.dispose().catch(log);
      return { ok: false, message: "The focused workspace changed." };
    }
    const fail = (message, status) => {
      mine.settled = { ok: false, message };
      showStatus(status).catch(log);
      return mine.settled;
    };
    if (result.kind === "missing") return fail(MISSING_MESSAGE, { kind: "missing" });
    if (result.kind === "failed") {
      const message = `Could not start lid-lsp: ${result.message}`;
      return fail(message, { kind: "failed", message });
    }
    const { server } = result;
    if (!supportsNavigator(server.capabilities)) {
      server.dispose().catch(log);
      return fail(UNSUPPORTED_MESSAGE, { kind: "unsupported" });
    }
    server.onNotification((method, params) => {
      if (session !== mine) return;
      if (method === "lid/graphChanged") tellPage({ type: "graphChanged" });
      else if (method === "lid/checkSummary") showStatus({ kind: "summary", summary: params }).catch(log);
    });
    server.onClose((message) => {
      server.dispose().catch(log);
      if (session !== mine) return;
      session = void 0;
      mine.stopped = true;
      orca.log(`LID: ${message}`);
      tellPage({ type: "serverUnavailable", message });
      showStatus({ kind: "failed", message }).catch(log);
    });
    mine.settled = { ok: true, server, root: mine.root };
    return mine.settled;
  }
  function ensure(root, retry) {
    if (session !== void 0 && session.root === root) {
      const failed2 = session.settled !== void 0 && !session.settled.ok;
      if (!(retry && failed2)) return session.ready;
    }
    stopSession();
    if (statusRoot !== void 0 && statusRoot !== root) showStatus(void 0).catch(log);
    statusRoot = root;
    const mine = { root, ready: Promise.resolve({ ok: false, message: "" }), settled: void 0, stopped: false };
    session = mine;
    mine.ready = start(mine);
    return mine.ready;
  }
  async function serverForFocus(retry) {
    const generation = newestSync;
    const resolved = await resolve2();
    if (stopped) return { ok: false, message: "The LID plugin stopped." };
    if (generation !== newestSync) return { ok: false, message: "The focused workspace changed." };
    if (!resolved.ok) return { ok: false, message: resolved.notice };
    watch3(resolved.workspace.root);
    return ensure(resolved.workspace.root, retry);
  }
  async function sync(tell) {
    const mine = ++newestSync;
    const resolved = await resolve2();
    if (stopped || mine !== newestSync) return;
    if (!resolved.ok) {
      stopSession();
      watch3(void 0);
      statusRoot = void 0;
      await showStatus(void 0);
      if (tell) tellPage({ type: "serverUnavailable", message: resolved.notice });
      return;
    }
    watch3(resolved.workspace.root);
    const ensured = await ensure(resolved.workspace.root, false);
    if (!tell || stopped || mine !== newestSync) return;
    tellPage(ensured.ok ? { type: "graphChanged" } : { type: "serverUnavailable", message: ensured.message });
  }
  const scheduleSync = debounced(() => sync(true));
  const scheduleReload = debounced(async () => {
    const ensured = await serverForFocus(false);
    if (!ensured.ok) return;
    const uri = pathToFileURL2(path.join(ensured.root, "docs", "arrows", "index.yaml")).href;
    ensured.server.notify("workspace/didChangeWatchedFiles", { changes: [{ uri, type: 2 }] });
  });
  function relativeToWorkspace(root, file) {
    const direct = insideWorkspace(root, file);
    if (direct !== void 0) return direct;
    try {
      return insideWorkspace(deps2.realpath(root), file);
    } catch {
      return void 0;
    }
  }
  async function answer(input) {
    const message = isRecord(input) ? input : {};
    switch (message.type) {
      case "ready": {
        const ensured = await serverForFocus(true);
        return ensured.ok ? { type: "graphChanged" } : { type: "serverUnavailable", message: ensured.message };
      }
      case "lsp": {
        const { id, method, params } = message;
        if (typeof id !== "number" || typeof method !== "string") {
          throw refuse("An lsp message needs a numeric id and a method.");
        }
        if (!allowed(method, params)) {
          return { type: "lspError", id, message: `${method} is not allowed from the Navigator.` };
        }
        const ensured = await serverForFocus(false);
        if (!ensured.ok) return { type: "lspError", id, message: ensured.message };
        try {
          const result = await ensured.server.request(method, params);
          return { type: "lspResult", id, result: JSON.parse(JSON.stringify(result ?? null)) };
        } catch (error) {
          return { type: "lspError", id, message: reason(error) };
        }
      }
      case "openFile": {
        if (typeof message.path !== "string") break;
        const resolved = await resolve2();
        if (!resolved.ok) throw refuse(resolved.notice);
        const { workspaceId, root } = resolved.workspace;
        try {
          const relative2 = relativeToWorkspace(root, message.path);
          if (relative2 === void 0) throw refuse(`${message.path} is outside the workspace.`);
          if (!deps2.isFile(path.join(root, relative2))) throw refuse(`${relative2} does not exist.`);
          await orca.host.call("editor.open", { workspaceId, path: relative2 });
        } catch (error) {
          orca.log(`LID: could not open ${message.path}: ${reason(error)}`);
          throw error;
        }
        return null;
      }
    }
    throw refuse("Unknown Navigator message.");
  }
  const checkTerminals = /* @__PURE__ */ new Map();
  let pressQueue = Promise.resolve();
  const openCheckTerminal = async (workspaceId) => {
    const previous = checkTerminals.get(workspaceId);
    if (previous !== void 0) {
      checkTerminals.delete(workspaceId);
      try {
        const { terminals } = await orca.host.call("terminal.list", { workspaceId });
        if (terminals.some((terminal) => terminal.id === previous)) {
          await orca.host.call("terminal.close", { terminalId: previous });
        }
      } catch (error) {
        orca.log(`LID: could not replace the lidc check terminal: ${reason(error)}`);
      }
    }
    const { terminalId } = await orca.host.call("terminal.create", {
      workspaceId,
      title: "lidc check",
      command: "lidc check"
    });
    checkTerminals.set(workspaceId, terminalId);
    try {
      await orca.host.call("terminal.focus", { terminalId });
    } catch (error) {
      orca.log(`LID: could not focus the lidc check terminal: ${reason(error)}`);
    }
  };
  const disposables = [
    orca.panels.handle("navigator.bridge", answer),
    orca.events.on("workspace.changed", () => {
      scheduleSync();
    }),
    // Observe only: returning nothing lets the save and the tool call go on untouched.
    orca.hooks.on("editor.save.before", () => {
      scheduleReload();
    }),
    orca.hooks.on("agent.tool.after", () => {
      scheduleReload();
    }),
    // Chat agents fire no tool hooks; they only report status. Reload when an agent
    // stops (done, blocked, waiting) rather than on every update while it works.
    // Deliberately not filtered by event.workspaceId: an agent in another worktree of the
    // same repository can change files this one shares, and a reload is debounced and
    // idempotent, so an extra one costs little.
    orca.events.on("agent.status.changed", (event) => {
      if (event.state !== "working") scheduleReload();
    }),
    orca.commands.register("lid.check", () => {
      const run = pressQueue.then(async () => {
        const resolved = await resolve2();
        if (!resolved.ok) return resolved.notice;
        await openCheckTerminal(resolved.workspace.workspaceId);
        scheduleReload();
        return "Running lidc check in a terminal.";
      });
      pressQueue = run.catch(() => void 0);
      return run;
    })
  ];
  sync(false).catch(log);
  return () => {
    stopped = true;
    for (const timer of timers) clearTimeout(timer);
    timers.clear();
    stopSession();
    watching?.dispose();
    watching = void 0;
    for (const disposable of disposables) disposable.dispose();
  };
}

// src/main.ts
var STDERR_LINES = 20;
var EXIT_GRACE_MS = 3e3;
var EXIT_REPORT_WAIT_MS = 1e3;
var ANSI = /\x1b\[[0-9;]*m/g;
var ROUTINE = /^\S+\s+(INFO|DEBUG|TRACE)\s/;
function exitReason(lines) {
  const plain = lines.map((line) => line.replace(ANSI, "").trim()).filter((line) => line !== "");
  const panic = plain.findLastIndex((line) => line.includes("panicked at"));
  if (panic >= 0) {
    const message = plain[panic + 1];
    return message === void 0 || message.startsWith("note:") ? plain[panic] : `${plain[panic]} ${message}`;
  }
  return plain.findLast((line) => !ROUTINE.test(line) && !line.startsWith("note:"));
}
async function startServer(root, command = "lid-lsp", args = []) {
  const child = spawn(command, args, {
    cwd: root,
    stdio: ["pipe", "pipe", "pipe"],
    // Plain log lines, so the last one can say why it exited.
    env: { ...process.env, NO_COLOR: "1" }
  });
  const stderr = [];
  let partial = "";
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => {
    const lines = (partial + chunk).split("\n");
    partial = lines.pop() ?? "";
    stderr.push(...lines);
    stderr.splice(0, stderr.length - STDERR_LINES);
  });
  child.stdin.on("error", () => void 0);
  const spawnError = await new Promise((resolve2) => {
    child.once("spawn", () => resolve2(void 0));
    child.on("error", (error) => resolve2(error));
  });
  if (spawnError !== void 0) {
    if (spawnError.code === "ENOENT" && !fs.existsSync(root)) {
      return { kind: "failed", message: `${root} no longer exists.` };
    }
    if (spawnError.code === "ENOENT") return { kind: "missing" };
    return { kind: "failed", message: spawnError.message };
  }
  const exitMessage = () => {
    const why = exitReason([...stderr, partial]);
    if (why !== void 0) return `lid-lsp exited: ${why}`;
    if (child.exitCode !== null) return `lid-lsp exited with code ${child.exitCode}.`;
    if (child.signalCode !== null) return `lid-lsp was stopped by ${child.signalCode}.`;
    return "lid-lsp exited.";
  };
  const exited = new Promise((resolve2) => {
    child.once("close", () => resolve2());
    child.stdout.once("close", () => setTimeout(resolve2, EXIT_REPORT_WAIT_MS).unref());
  });
  const kill = () => {
    if (child.exitCode === null && child.signalCode === null) child.kill();
  };
  try {
    const server = await connectServer(child.stdout, child.stdin, root, { exitMessage });
    return {
      kind: "started",
      server: {
        ...server,
        onClose: (handler) => server.onClose(() => {
          void exited.then(() => handler(exitMessage()));
        }),
        dispose: async () => {
          await server.dispose();
          setTimeout(kill, EXIT_GRACE_MS).unref();
        }
      }
    };
  } catch (error) {
    kill();
    return { kind: "failed", message: reason(error) };
  }
}
function watch2(root, onChange, onLost) {
  const watcher = fs.watch(path2.join(root, "docs"), { recursive: true }, (_event, file) => {
    const top = file === null ? void 0 : file.toString().split(path2.sep)[0];
    if (top === void 0 || top === "arrows" || top === "intent") onChange();
  });
  watcher.on("error", () => onLost());
  return { dispose: () => watcher.close() };
}
var deps = {
  debounceMs: 400,
  hasIndex: (root) => fs.existsSync(path2.join(root, "docs", "arrows", "index.yaml")),
  isFile: (file) => fs.statSync(file, { throwIfNoEntry: false })?.isFile() === true,
  realpath: (file) => fs.realpathSync(file),
  startServer: (root) => startServer(root),
  watch: watch2
};
var stop;
function activate(orca) {
  stop = activateWith(orca, deps);
}
function deactivate() {
  stop?.();
  stop = void 0;
}
export {
  deactivate,
  activate as default,
  exitReason,
  startServer
};
