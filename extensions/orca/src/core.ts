// The plugin worker's behaviour, with everything that touches the disk or starts lid-lsp
// passed in as `Deps` so it can be tested against Orca's mock host.
//
// The Navigator page (extensions/navigator-ui) talks to the worker through one handled request,
// `navigator.bridge`, carrying the page's bridge envelope; the worker answers it, forwarding
// `lsp` messages to the lid-lsp it runs for the focused workspace. Only small messages go the
// other way through `navigator.changed`, since Orca limits what a worker may post.
import * as path from 'node:path'
import { pathToFileURL } from 'node:url'
import type { OrcaWorkerApi } from 'orca/worker'
import { type StatusInput, statusItem } from './check'
import { type Server, supportsNavigator } from './server'

export type StartResult =
  | { kind: 'started'; server: Server }
  /** No `lid-lsp` on PATH. */
  | { kind: 'missing' }
  | { kind: 'failed'; message: string }

export type Deps = {
  /** How long to wait for a burst of changes to settle before acting on it. */
  debounceMs: number
  /** Does `<root>/docs/arrows/index.yaml` exist? */
  hasIndex(root: string): boolean
  /** Is this an existing regular file? */
  isFile(file: string): boolean
  /** The canonical path of an existing file or folder. Throws when it does not exist. */
  realpath(file: string): string
  /** Starts lid-lsp for `root` and runs the initialize handshake. */
  startServer(root: string): Promise<StartResult>
  /** Calls `onChange` when anything under docs/arrows/ or docs/intent/ changes, and `onLost` once
   *  if it can no longer watch (the folder went away). Throws when it cannot start. */
  watch(root: string, onChange: () => void, onLost: () => void): { dispose(): void }
}

const STATUS_ID = 'lid-check'

export const MISSING_MESSAGE =
  'lid-lsp is not on PATH. Install it (brew install lid-tooling, or install.sh --lsp) and restart Orca.'
export const UNSUPPORTED_MESSAGE = 'This lid-lsp does not support the Navigator; update lid-tooling.'

type Workspace = { workspaceId: string; root: string }
type Resolved = { ok: true; workspace: Workspace } | { ok: false; notice: string }

/** What the page sends: the bridge envelope of extensions/navigator-ui/README.md. */
type PageMessage = { type?: unknown; id?: unknown; method?: unknown; params?: unknown; path?: unknown }

/** What the worker answers or posts to the page. */
type HostMessage =
  | { type: 'lspResult'; id: number; result: unknown }
  | { type: 'lspError'; id: number; message: string }
  | { type: 'graphChanged' }
  | { type: 'serverUnavailable'; message: string }

type Ensured = { ok: true; server: Server; root: string } | { ok: false; message: string }

/** One lid-lsp, for one workspace root, from the moment it is asked for until it stops. */
type Session = { root: string; ready: Promise<Ensured>; settled: Ensured | undefined; stopped: boolean }

export function reason(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

function refuse(message: string): Error {
  return Object.assign(new Error(message), { code: 'invalid_params' })
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

/** The requests the page may send to lid-lsp, with the parameter shapes it sends them with. */
function allowed(method: string, params: unknown): boolean {
  if (method === 'lid/graph') return isRecord(params)
  if (method === 'workspace/executeCommand') {
    return isRecord(params) && typeof params.command === 'string' && Array.isArray(params.arguments)
  }
  return false
}

/** `file` relative to `root` with `/` separators, or undefined when it is not inside it. */
export function insideWorkspace(root: string, file: string): string | undefined {
  const relative = path.relative(root, path.resolve(root, file))
  const outside = relative === '..' || relative.startsWith(`..${path.sep}`) || path.isAbsolute(relative)
  if (relative === '' || outside) return undefined
  return relative.split(path.sep).join('/')
}

/** Wires the worker up and returns the function that tears it down. */
export function activateWith(orca: OrcaWorkerApi, deps: Deps): () => void {
  let watching: { root: string; dispose(): void } | undefined
  let session: Session | undefined
  // The root the status item last spoke for, so a switch can clear what it showed.
  let statusRoot: string | undefined
  // Follows focus: only the newest sync may act, since workspace.list can be slow.
  let newestSync = 0
  let stopped = false
  const timers = new Set<ReturnType<typeof setTimeout>>()

  const log = (error: unknown): void => orca.log(`LID: ${reason(error)}`)

  /** Runs `action` once, `debounceMs` after the last call. Failures are logged, never thrown. */
  function debounced(action: () => Promise<void>): () => void {
    let timer: ReturnType<typeof setTimeout> | undefined
    return () => {
      if (stopped) return
      if (timer !== undefined) {
        clearTimeout(timer)
        timers.delete(timer)
      }
      timer = setTimeout(() => {
        timers.delete(timer!)
        timer = undefined
        action().catch(log)
      }, deps.debounceMs)
      timers.add(timer)
    }
  }

  async function resolve(): Promise<Resolved> {
    const context = await orca.host.call('workspace.readContext', {})
    if (context === null || context.workspaceId === undefined) {
      return { ok: false, notice: 'Open a workspace to see its intent graph.' }
    }
    const { workspaces } = await orca.host.call('workspace.list', {})
    const listed = workspaces.find((workspace) => workspace.id === context.workspaceId)
    if (listed === undefined) {
      return { ok: false, notice: 'Orca does not list the focused workspace, so its folder is unknown.' }
    }
    if (listed.hostId !== null && listed.hostId !== 'local') {
      return {
        ok: false,
        notice: `${listed.name} is on ${listed.hostId}. The LID plugin reads files on this computer only.`
      }
    }
    if (!deps.hasIndex(listed.path)) {
      return {
        ok: false,
        notice: `${listed.name} has no docs/arrows/index.yaml. Run \`lidc init\` to start a LID project.`
      }
    }
    return { ok: true, workspace: { workspaceId: context.workspaceId, root: listed.path } }
  }

  function watch(root: string | undefined): void {
    if (watching?.root === root) return
    watching?.dispose()
    watching = undefined
    if (root === undefined || stopped) return
    // A watcher that dies or cannot start leaves `watching` unset, so the next read re-arms it.
    const onLost = (): void => {
      if (watching?.root !== root) return
      watching.dispose()
      watching = undefined
      orca.log(`LID: stopped watching ${root}; the view refreshes when it is next opened.`)
    }
    try {
      watching = { root, dispose: deps.watch(root, scheduleReload, onLost).dispose }
    } catch (error) {
      orca.log(`LID: cannot watch ${root}: ${reason(error)}`)
    }
  }

  async function showStatus(input: StatusInput | undefined): Promise<void> {
    if (stopped) return
    const item = input === undefined ? undefined : statusItem(input)
    await orca.host.call(
      'statusBar.update',
      item === undefined ? { id: STATUS_ID, visible: false } : { id: STATUS_ID, visible: true, ...item }
    )
  }

  function tellPage(message: HostMessage): void {
    if (!stopped) orca.panels.post('navigator.changed', message)
  }

  function stopSession(): void {
    const current = session
    session = undefined
    if (current === undefined) return
    current.stopped = true
    // A start still running is stopped when it arrives (see `start`).
    if (current.settled?.ok === true) current.settled.server.dispose().catch(log)
  }

  async function start(mine: Session): Promise<Ensured> {
    let result: StartResult
    try {
      result = await deps.startServer(mine.root)
    } catch (error) {
      result = { kind: 'failed', message: reason(error) }
    }
    if (mine.stopped || stopped) {
      if (result.kind === 'started') result.server.dispose().catch(log)
      return { ok: false, message: 'The focused workspace changed.' }
    }
    const fail = (message: string, status: StatusInput): Ensured => {
      mine.settled = { ok: false, message }
      showStatus(status).catch(log)
      return mine.settled
    }
    if (result.kind === 'missing') return fail(MISSING_MESSAGE, { kind: 'missing' })
    if (result.kind === 'failed') {
      const message = `Could not start lid-lsp: ${result.message}`
      return fail(message, { kind: 'failed', message })
    }

    const { server } = result
    if (!supportsNavigator(server.capabilities)) {
      server.dispose().catch(log)
      return fail(UNSUPPORTED_MESSAGE, { kind: 'unsupported' })
    }
    server.onNotification((method, params) => {
      if (session !== mine) return
      if (method === 'lid/graphChanged') tellPage({ type: 'graphChanged' })
      else if (method === 'lid/checkSummary') showStatus({ kind: 'summary', summary: params }).catch(log)
    })
    server.onClose((message) => {
      // Ends its input too, so a process that is still running stops (closed on a bad frame).
      server.dispose().catch(log)
      if (session !== mine) return
      session = undefined
      mine.stopped = true
      orca.log(`LID: ${message}`)
      tellPage({ type: 'serverUnavailable', message })
      showStatus({ kind: 'failed', message }).catch(log)
    })
    mine.settled = { ok: true, server, root: mine.root }
    return mine.settled
  }

  /** The lid-lsp for `root`, started if need be. A failed start is tried again only with `retry`. */
  function ensure(root: string, retry: boolean): Promise<Ensured> {
    if (session !== undefined && session.root === root) {
      const failed = session.settled !== undefined && !session.settled.ok
      if (!(retry && failed)) return session.ready
    }
    stopSession()
    // The status item still shows the previous workspace's result: hide it until the new
    // lid-lsp reports, rather than show counts that belong elsewhere.
    if (statusRoot !== undefined && statusRoot !== root) showStatus(undefined).catch(log)
    statusRoot = root
    const mine: Session = { root, ready: Promise.resolve({ ok: false, message: '' }), settled: undefined, stopped: false }
    session = mine
    mine.ready = start(mine)
    return mine.ready
  }

  /** The server for the focused workspace, or why there is none. Arms the watcher on the way. */
  async function serverForFocus(retry: boolean): Promise<Ensured> {
    const generation = newestSync
    const resolved = await resolve()
    if (stopped) return { ok: false, message: 'The LID plugin stopped.' }
    // A workspace change while resolving: that focus is stale, and sync() owns the switch.
    if (generation !== newestSync) return { ok: false, message: 'The focused workspace changed.' }
    if (!resolved.ok) return { ok: false, message: resolved.notice }
    watch(resolved.workspace.root)
    return ensure(resolved.workspace.root, retry)
  }

  async function sync(tell: boolean): Promise<void> {
    const mine = ++newestSync
    const resolved = await resolve()
    if (stopped || mine !== newestSync) return
    if (!resolved.ok) {
      stopSession()
      watch(undefined)
      statusRoot = undefined
      await showStatus(undefined)
      if (tell) tellPage({ type: 'serverUnavailable', message: resolved.notice })
      return
    }
    watch(resolved.workspace.root)
    const ensured = await ensure(resolved.workspace.root, false)
    if (!tell || stopped || mine !== newestSync) return
    tellPage(ensured.ok ? { type: 'graphChanged' } : { type: 'serverUnavailable', message: ensured.message })
  }

  const scheduleSync = debounced(() => sync(true))

  // lid-lsp does not watch files itself: it reloads on didChangeWatchedFiles, whatever it names.
  const scheduleReload = debounced(async () => {
    const ensured = await serverForFocus(false)
    if (!ensured.ok) return
    const uri = pathToFileURL(path.join(ensured.root, 'docs', 'arrows', 'index.yaml')).href
    ensured.server.notify('workspace/didChangeWatchedFiles', { changes: [{ uri, type: 2 }] })
  })

  /** `file` relative to `root`. lid-lsp reports canonical paths, and Orca's folder may not be
   *  one (a symlink on the way, /tmp on macOS), so the canonical root is tried as well. */
  function relativeToWorkspace(root: string, file: string): string | undefined {
    const direct = insideWorkspace(root, file)
    if (direct !== undefined) return direct
    try {
      return insideWorkspace(deps.realpath(root), file)
    } catch {
      // The folder is gone: nothing in it can be opened.
      return undefined
    }
  }

  async function answer(input: unknown): Promise<HostMessage | null> {
    const message: PageMessage = isRecord(input) ? input : {}
    switch (message.type) {
      case 'ready': {
        const ensured = await serverForFocus(true)
        return ensured.ok ? { type: 'graphChanged' } : { type: 'serverUnavailable', message: ensured.message }
      }
      case 'lsp': {
        const { id, method, params } = message
        if (typeof id !== 'number' || typeof method !== 'string') {
          throw refuse('An lsp message needs a numeric id and a method.')
        }
        if (!allowed(method, params)) {
          return { type: 'lspError', id, message: `${method} is not allowed from the Navigator.` }
        }
        const ensured = await serverForFocus(false)
        if (!ensured.ok) return { type: 'lspError', id, message: ensured.message }
        try {
          const result = await ensured.server.request(method, params)
          // Through JSON: Orca's bridge refuses an answer with undefined fields.
          return { type: 'lspResult', id, result: JSON.parse(JSON.stringify(result ?? null)) as unknown }
        } catch (error) {
          return { type: 'lspError', id, message: reason(error) }
        }
      }
      case 'openFile': {
        if (typeof message.path !== 'string') break
        const resolved = await resolve()
        if (!resolved.ok) throw refuse(resolved.notice)
        const { workspaceId, root } = resolved.workspace
        try {
          const relative = relativeToWorkspace(root, message.path)
          if (relative === undefined) throw refuse(`${message.path} is outside the workspace.`)
          if (!deps.isFile(path.join(root, relative))) throw refuse(`${relative} does not exist.`)
          // editor.open has no line parameter, so a spec opens at the top of its file.
          await orca.host.call('editor.open', { workspaceId, path: relative })
        } catch (error) {
          // The page shows nothing for a file it could not open; the log says why.
          orca.log(`LID: could not open ${message.path}: ${reason(error)}`)
          throw error
        }
        return null
      }
    }
    throw refuse('Unknown Navigator message.')
  }

  // The lidc check terminal this worker last opened in each workspace, by id rather than by
  // title: titles are not unique, and Orca lets a plugin close any terminal of the focused
  // workspace, including one the user happened to name "lidc check".
  const checkTerminals = new Map<string, string>()
  let pressQueue: Promise<unknown> = Promise.resolve()

  // Replace the previous check terminal rather than reuse it: it may still be running, or
  // hold text typed at its prompt. Every press ends with a fresh terminal running the check,
  // even when the old one cannot be found or closed (or Orca predates terminal.list).
  const openCheckTerminal = async (workspaceId: string): Promise<void> => {
    const previous = checkTerminals.get(workspaceId)
    if (previous !== undefined) {
      checkTerminals.delete(workspaceId)
      try {
        // A truncated list that leaves it out counts as gone: one extra tab at worst.
        const { terminals } = await orca.host.call('terminal.list', { workspaceId })
        if (terminals.some((terminal) => terminal.id === previous)) {
          await orca.host.call('terminal.close', { terminalId: previous })
        }
      } catch (error) {
        orca.log(`LID: could not replace the lidc check terminal: ${reason(error)}`)
      }
    }
    const { terminalId } = await orca.host.call('terminal.create', {
      workspaceId,
      title: 'lidc check',
      command: 'lidc check'
    })
    checkTerminals.set(workspaceId, terminalId)
    // terminal.create opens it in the background; focus is desktop-only and best effort.
    try {
      await orca.host.call('terminal.focus', { terminalId })
    } catch (error) {
      orca.log(`LID: could not focus the lidc check terminal: ${reason(error)}`)
    }
  }

  const disposables = [
    orca.panels.handle('navigator.bridge', answer),

    orca.events.on('workspace.changed', () => {
      scheduleSync()
    }),

    // Observe only: returning nothing lets the save and the tool call go on untouched.
    orca.hooks.on('editor.save.before', () => {
      scheduleReload()
    }),
    orca.hooks.on('agent.tool.after', () => {
      scheduleReload()
    }),
    // Chat agents fire no tool hooks; they only report status. Reload when an agent
    // stops (done, blocked, waiting) rather than on every update while it works.
    // Deliberately not filtered by event.workspaceId: an agent in another worktree of the
    // same repository can change files this one shares, and a reload is debounced and
    // idempotent, so an extra one costs little.
    orca.events.on('agent.status.changed', (event) => {
      if (event.state !== 'working') scheduleReload()
    }),

    orca.commands.register('lid.check', () => {
      // One press at a time: two overlapping presses would both find no terminal to
      // replace and open two tabs. A failed press must not stop the next one.
      const run = pressQueue.then(async () => {
        const resolved = await resolve()
        if (!resolved.ok) return resolved.notice
        await openCheckTerminal(resolved.workspace.workspaceId)
        // Picks up changes the watcher and hooks did not see, such as source files edited elsewhere.
        scheduleReload()
        return 'Running lidc check in a terminal.'
      })
      pressQueue = run.catch(() => undefined)
      return run
    })
  ]

  sync(false).catch(log)

  return () => {
    stopped = true
    for (const timer of timers) clearTimeout(timer)
    timers.clear()
    stopSession()
    watching?.dispose()
    watching = undefined
    for (const disposable of disposables) disposable.dispose()
  }
}
