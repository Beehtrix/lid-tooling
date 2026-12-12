import { assert, hostError, mockHost, mountWorker, test } from 'orca/testing'
import { activateWith, insideWorkspace, type Deps, type StartResult } from './core'
import type { Server } from './server'

const ROOT = '/work/shop'
const WS = 'proj::/work/shop'
const CAPS = ['workspace:read', 'workspace:write', 'terminal:send', 'agent:read']
const GRAPH = { nodes: [{ id: 'auth', label: 'auth', status: 'MAPPED' }], edges: [], clusters: {} }
const V1 = { experimental: { lidNavigator: { version: 1 } } }
const INDEX_CHANGED = { changes: [{ uri: 'file:///work/shop/docs/arrows/index.yaml', type: 2 }] }

const focused = { workspaceId: WS, branch: 'main', displayName: 'shop', terminals: [] }
const listed = (hostId: string | null = 'local') => ({
  workspaces: [{ id: WS, kind: 'folder', name: 'shop', path: ROOT, branch: null, hostId }],
  truncated: false
})
const blog = {
  context: { ...focused, workspaceId: 'proj::/work/blog', displayName: 'blog' },
  list: {
    workspaces: [{ id: 'proj::/work/blog', kind: 'folder', name: 'blog', path: '/work/blog', branch: null, hostId: 'local' }],
    truncated: false
  }
}

type Call = { method: string; params: unknown }

/** A stand-in for a running lid-lsp: records what it is sent and lets a test push notifications or close it. */
function fakeServer(capabilities: unknown = V1) {
  const requests: Call[] = []
  const notes: Call[] = []
  let notify: (method: string, params: unknown) => void = () => undefined
  let close: (message: string) => void = () => undefined
  let disposed = 0
  const fake = {
    requests,
    notes,
    disposed: () => disposed,
    answer: async (method: string, _params: unknown): Promise<unknown> => (method === 'lid/graph' ? GRAPH : null),
    send: (method: string, params: unknown) => notify(method, params),
    exit: (message: string) => close(message),
    server: {
      capabilities,
      request: (method: string, params: unknown): Promise<unknown> => {
        requests.push({ method, params })
        return fake.answer(method, params)
      },
      notify: (method: string, params: unknown) => {
        notes.push({ method, params })
      },
      onNotification: (handler: (method: string, params: unknown) => void) => {
        notify = handler
      },
      onClose: (handler: (message: string) => void) => {
        close = handler
      },
      dispose: async () => {
        disposed += 1
      }
    } satisfies Server
  }
  return fake
}

function setup(overrides: Partial<Deps> = {}, results: Record<string, unknown> = {}) {
  const watched: string[] = []
  const unwatched: string[] = []
  const started: string[] = []
  const servers: ReturnType<typeof fakeServer>[] = []
  let fire: () => void = () => undefined
  let lose: () => void = () => undefined
  const deps: Deps = {
    debounceMs: 0,
    hasIndex: () => true,
    isFile: () => true,
    realpath: (file) => file,
    startServer: async (root): Promise<StartResult> => {
      started.push(root)
      const fake = fakeServer()
      servers.push(fake)
      return { kind: 'started', server: fake.server }
    },
    watch: (root, onChange, onLost) => {
      watched.push(root)
      fire = onChange
      lose = onLost
      return { dispose: () => { unwatched.push(root) } }
    },
    ...overrides
  }
  const host = mockHost({
    capabilities: CAPS,
    results: {
      'workspace.readContext': focused,
      'workspace.list': listed(),
      'editor.open': { opened: true },
      'statusBar.update': { ok: true },
      'terminal.create': { terminalId: 'term_1' },
      ...results
    }
  })
  let stop: () => void = () => undefined
  const mount = () =>
    mountWorker({ default: (orca) => { stop = activateWith(orca, deps) }, deactivate: () => stop() }, { host })
  return {
    host,
    mount,
    watched,
    unwatched,
    started,
    servers,
    server: () => servers.at(-1)!,
    changeFiles: () => fire(),
    loseWatcher: () => lose()
  }
}

const tick = () => new Promise((resolve) => setTimeout(resolve, 10))
const lastStatus = (host: ReturnType<typeof mockHost>) => host.callsOf('statusBar.update').at(-1)
const bridge = (worker: { request(name: string, input?: unknown): Promise<unknown> }, message: unknown) =>
  worker.request('navigator.bridge', message)
const lsp = (id: number, method: string, params: unknown) => ({ type: 'lsp', id, method, params })
const watchedFilesSent = (fake: ReturnType<typeof fakeServer>) =>
  fake.notes.filter((note) => note.method === 'workspace/didChangeWatchedFiles')
const changed = (count: number) => Array.from({ length: count }, () => ({
  method: 'workspace/didChangeWatchedFiles',
  params: INDEX_CHANGED
}))

// ── The bridge ───────────────────────────────────────────────────────────────

test('ready starts lid-lsp for the focused LID workspace and answers graphChanged', async () => {
  const { mount, started, watched } = setup()
  const worker = await mount()
  assert.deepEqual(await bridge(worker, { type: 'ready' }), { type: 'graphChanged' })
  assert.deepEqual(started, [ROOT])
  assert.deepEqual(watched, [ROOT])
  await worker.deactivate()
})

test('concurrent requests share one server start', async () => {
  const { mount, started } = setup()
  const worker = await mount()
  await Promise.all([bridge(worker, { type: 'ready' }), bridge(worker, lsp(1, 'lid/graph', {})), bridge(worker, { type: 'ready' })])
  assert.deepEqual(started, [ROOT])
})

test('lid/graph is forwarded and answered with the same id', async () => {
  const { mount, server } = setup()
  const worker = await mount()
  assert.deepEqual(await bridge(worker, lsp(7, 'lid/graph', {})), { type: 'lspResult', id: 7, result: GRAPH })
  assert.deepEqual(server().requests, [{ method: 'lid/graph', params: {} }])
})

test('the result is sent as plain JSON: Orca refuses an answer with undefined fields', async () => {
  const { mount, server } = setup()
  const worker = await mount()
  await bridge(worker, { type: 'ready' })
  server().answer = async () => ({ nodes: [{ id: 'solo', next: undefined }], edges: [] })
  assert.deepEqual(await bridge(worker, lsp(1, 'lid/graph', {})), {
    type: 'lspResult',
    id: 1,
    result: { nodes: [{ id: 'solo' }], edges: [] }
  })
})

test('an edit is forwarded as workspace/executeCommand', async () => {
  const { mount, server } = setup()
  const worker = await mount()
  const params = { command: 'lid.navigator.addSegment', arguments: [{ id: 'billing' }] }
  assert.deepEqual(await bridge(worker, lsp(2, 'workspace/executeCommand', params)), {
    type: 'lspResult',
    id: 2,
    result: null
  })
  assert.deepEqual(server().requests, [{ method: 'workspace/executeCommand', params }])
})

test('a JSON-RPC error is answered lspError with its message', async () => {
  const { mount, server } = setup()
  const worker = await mount()
  await bridge(worker, { type: 'ready' })
  server().answer = async () => { throw new Error('No segment named ghost.') }
  assert.deepEqual(
    await bridge(worker, lsp(3, 'workspace/executeCommand', { command: 'lid.navigator.rename', arguments: [] })),
    { type: 'lspError', id: 3, message: 'No segment named ghost.' }
  )
})

test('only lid/graph and workspace/executeCommand reach the server', async () => {
  const { mount, server } = setup()
  const worker = await mount()
  await bridge(worker, { type: 'ready' })
  const refused = [
    lsp(1, 'textDocument/hover', {}),
    lsp(2, 'shutdown', null),
    lsp(3, 'lid/graph', null),
    lsp(4, 'lid/graph', []),
    lsp(5, 'lid/graph', 'root'),
    lsp(6, 'workspace/executeCommand', { arguments: [] }),
    lsp(7, 'workspace/executeCommand', { command: 5, arguments: [] }),
    lsp(8, 'workspace/executeCommand', { command: 'lid.navigator.rename', arguments: {} }),
    lsp(9, 'workspace/executeCommand', null)
  ]
  for (const message of refused) {
    const answer = (await bridge(worker, message)) as { type: string; id: number; message: string }
    assert.equal(answer.type, 'lspError', JSON.stringify(message))
    assert.equal(answer.id, message.id)
    assert.match(answer.message, /not allowed/)
  }
  assert.deepEqual(server().requests, [])
})

test('an lsp message without a numeric id or string method is refused', async () => {
  const { mount } = setup()
  const worker = await mount()
  await assert.rejects(bridge(worker, { type: 'lsp', id: 'x', method: 'lid/graph', params: {} }), /lsp message/)
  await assert.rejects(bridge(worker, { type: 'lsp', id: 1, params: {} }), /lsp message/)
})

test('unknown messages are refused', async () => {
  const { mount } = setup()
  const worker = await mount()
  await assert.rejects(bridge(worker, { type: 'addSegment' }), /Unknown Navigator message/)
  await assert.rejects(bridge(worker, 'nonsense'), /Unknown Navigator message/)
})

test('lid/graphChanged from the server tells the page to reload', async () => {
  const { mount, server } = setup()
  const worker = await mount()
  await bridge(worker, { type: 'ready' })
  const before = worker.posts.length
  server().send('lid/graphChanged', {})
  assert.deepEqual(worker.posts.slice(before), [{ event: 'navigator.changed', payload: { type: 'graphChanged' } }])
})

test('other server notifications are ignored', async () => {
  const { mount, server, host } = setup()
  const worker = await mount()
  await bridge(worker, { type: 'ready' })
  const posts = worker.posts.length
  const updates = host.callsOf('statusBar.update').length
  server().send('textDocument/publishDiagnostics', { uri: 'file:///x', diagnostics: [] })
  server().send('window/logMessage', { type: 3, message: 'hi' })
  assert.equal(worker.posts.length, posts)
  assert.equal(host.callsOf('statusBar.update').length, updates)
})

// ── Opening files ────────────────────────────────────────────────────────────

test('openFile opens a file inside the workspace by relative path and answers nothing', async () => {
  const { host, mount } = setup()
  const worker = await mount()
  assert.equal(await bridge(worker, { type: 'openFile', path: `${ROOT}/docs/intent/auth/auth-specs.md`, line: 7 }), null)
  assert.deepEqual(host.callsOf('editor.open'), [{ workspaceId: WS, path: 'docs/intent/auth/auth-specs.md' }])
})

test('openFile refuses paths outside the workspace and files that do not exist', async () => {
  const { host, mount } = setup({ isFile: (file) => !file.endsWith('ghost.md') })
  const worker = await mount()
  await assert.rejects(bridge(worker, { type: 'openFile', path: '/etc/passwd' }), /outside the workspace/)
  await assert.rejects(bridge(worker, { type: 'openFile', path: `${ROOT}/../other/a.md` }), /outside the workspace/)
  await assert.rejects(bridge(worker, { type: 'openFile', path: `${ROOT}/docs/ghost.md` }), /docs\/ghost\.md does not exist/)
  await assert.rejects(bridge(worker, { type: 'openFile' }), /Unknown Navigator message/)
  assert.deepEqual(host.callsOf('editor.open'), [])
})

test('openFile without a LID workspace fails with the notice', async () => {
  const { mount } = setup({}, { 'workspace.readContext': null })
  await assert.rejects(bridge(await mount(), { type: 'openFile', path: `${ROOT}/a.md` }), /Open a workspace/)
})

test('openFile accepts the canonical paths lid-lsp reports when Orca\'s folder is not canonical', async () => {
  const { host, mount } = setup({ realpath: (file) => (file === ROOT ? '/private/work/shop' : file) })
  const worker = await mount()
  assert.equal(await bridge(worker, { type: 'openFile', path: '/private/work/shop/docs/intent/a.md' }), null)
  assert.deepEqual(host.callsOf('editor.open'), [{ workspaceId: WS, path: 'docs/intent/a.md' }])
})

test('openFile outside both the folder and its canonical path is refused and logged', async () => {
  const { host, mount } = setup({ realpath: (file) => (file === ROOT ? '/private/work/shop' : file) })
  const worker = await mount()
  await assert.rejects(bridge(worker, { type: 'openFile', path: '/private/work/other/a.md' }), /outside the workspace/)
  assert.deepEqual(host.callsOf('editor.open'), [])
  assert.ok(worker.logs.some((line) => /could not open \/private\/work\/other\/a\.md: .*outside/.test(line)), worker.logs.join('|'))
})

test('openFile in a folder that is gone is refused, not a crash', async () => {
  const { mount } = setup({ realpath: () => { throw new Error('ENOENT') } })
  const worker = await mount()
  await assert.rejects(bridge(worker, { type: 'openFile', path: '/elsewhere/a.md' }), /outside the workspace/)
})

// ── No server ────────────────────────────────────────────────────────────────

test('says why there is no graph, without starting lid-lsp: no workspace, remote host, not a LID project', async () => {
  const cases: [Partial<Deps>, Record<string, unknown>, string][] = [
    [{}, { 'workspace.readContext': null }, 'Open a workspace to see its intent graph.'],
    [{}, { 'workspace.list': listed('ssh:build-box') }, 'shop is on ssh:build-box. The LID plugin reads files on this computer only.'],
    [{ hasIndex: () => false }, {}, 'shop has no docs/arrows/index.yaml. Run `lidc init` to start a LID project.'],
    [{}, { 'workspace.list': { workspaces: [], truncated: false } }, 'Orca does not list the focused workspace, so its folder is unknown.']
  ]
  for (const [deps, results, message] of cases) {
    const { mount, started, watched, host } = setup(deps, results)
    const worker = await mount()
    assert.deepEqual(await bridge(worker, { type: 'ready' }), { type: 'serverUnavailable', message })
    assert.deepEqual(await bridge(worker, lsp(1, 'lid/graph', {})), { type: 'lspError', id: 1, message })
    await tick()
    assert.deepEqual(started, [], message)
    assert.deepEqual(watched, [], message)
    assert.deepEqual(lastStatus(host), { id: 'lid-check', visible: false }, message)
  }
})

test('a workspace with a null host is on this computer', async () => {
  const { mount, started } = setup({}, { 'workspace.list': listed(null) })
  assert.deepEqual(await bridge(await mount(), { type: 'ready' }), { type: 'graphChanged' })
  assert.deepEqual(started, [ROOT])
})

test('a missing lid-lsp is explained in the panel and the status bar', async () => {
  const { mount, host } = setup({ startServer: async () => ({ kind: 'missing' }) })
  const worker = await mount()
  const answer = (await bridge(worker, { type: 'ready' })) as { type: string; message: string }
  assert.equal(answer.type, 'serverUnavailable')
  assert.match(answer.message, /lid-lsp is not on PATH/)
  assert.deepEqual(lastStatus(host), {
    id: 'lid-check',
    visible: true,
    text: 'LID: lid-lsp not found',
    icon: 'warning',
    tone: 'warning',
    tooltip: 'Install lid-lsp and make sure it is on PATH, then restart Orca.'
  })
})

test('a lid-lsp that cannot start says why', async () => {
  const { mount, host } = setup({ startServer: async () => ({ kind: 'failed', message: 'spawn EACCES' }) })
  const worker = await mount()
  assert.deepEqual(await bridge(worker, { type: 'ready' }), {
    type: 'serverUnavailable',
    message: 'Could not start lid-lsp: spawn EACCES'
  })
  assert.deepEqual(await bridge(worker, lsp(4, 'lid/graph', {})), {
    type: 'lspError',
    id: 4,
    message: 'Could not start lid-lsp: spawn EACCES'
  })
  assert.equal((lastStatus(host) as { tooltip: string }).tooltip, 'Could not start lid-lsp: spawn EACCES')
})

test('a startServer that throws is a failed start, not a dead worker', async () => {
  const { mount, host } = setup({ startServer: async () => { throw new Error('boom') } })
  const worker = await mount()
  assert.deepEqual(await bridge(worker, { type: 'ready' }), {
    type: 'serverUnavailable',
    message: 'Could not start lid-lsp: boom'
  })
  assert.equal((lastStatus(host) as { text: string }).text, 'LID: check failed')
})

for (const capabilities of [{}, { experimental: { lidNavigator: { version: 2 } } }]) {
  test(`a lid-lsp without Navigator v1 is stopped and reported as too old (${JSON.stringify(capabilities)})`, async () => {
    const fakes: ReturnType<typeof fakeServer>[] = []
    const { mount, host } = setup({
      startServer: async () => {
        const fake = fakeServer(capabilities)
        fakes.push(fake)
        return { kind: 'started', server: fake.server }
      }
    })
    const worker = await mount()
    assert.deepEqual(await bridge(worker, { type: 'ready' }), {
      type: 'serverUnavailable',
      message: 'This lid-lsp does not support the Navigator; update lid-tooling.'
    })
    assert.ok(fakes.length > 0)
    for (const fake of fakes) {
      assert.equal(fake.disposed(), 1)
      assert.deepEqual(fake.requests, [])
    }
    assert.equal((lastStatus(host) as { text: string }).text, 'LID: lid-lsp too old')
  })
}

test('a failed start is not retried by file changes, but is by the next ready', async () => {
  let attempts = 0
  const { mount, changeFiles } = setup({ startServer: async () => { attempts += 1; return { kind: 'missing' } } })
  const worker = await mount()
  await tick()
  assert.equal(attempts, 1)
  changeFiles()
  await tick()
  await bridge(worker, lsp(1, 'lid/graph', {}))
  assert.equal(attempts, 1)
  await bridge(worker, { type: 'ready' })
  assert.equal(attempts, 2)
})

// ── Server exits ─────────────────────────────────────────────────────────────

test('a server that exits fails its requests, tells the page and the status bar, and is restarted by the next ready', async () => {
  const { mount, server, started, host } = setup()
  const worker = await mount()
  await bridge(worker, { type: 'ready' })
  const first = server()
  let fail: (error: Error) => void = () => undefined
  first.answer = () => new Promise((_resolve, reject) => { fail = reject })
  const waiting = bridge(worker, lsp(5, 'lid/graph', {}))
  await tick()
  const before = worker.posts.length
  first.exit('lid-lsp exited: panicked at index.rs:12')
  fail(new Error('lid-lsp exited: panicked at index.rs:12'))
  assert.deepEqual(await waiting, { type: 'lspError', id: 5, message: 'lid-lsp exited: panicked at index.rs:12' })
  assert.deepEqual(worker.posts.slice(before), [{
    event: 'navigator.changed',
    payload: { type: 'serverUnavailable', message: 'lid-lsp exited: panicked at index.rs:12' }
  }])
  await tick()
  assert.deepEqual(lastStatus(host), {
    id: 'lid-check',
    visible: true,
    text: 'LID: check failed',
    icon: 'warning',
    tone: 'warning',
    tooltip: 'lid-lsp exited: panicked at index.rs:12'
  })
  assert.deepEqual(started, [ROOT])
  assert.deepEqual(await bridge(worker, { type: 'ready' }), { type: 'graphChanged' })
  assert.deepEqual(started, [ROOT, ROOT])
  // Disposed on close so a process that is somehow still running gets its input closed.
  assert.equal(first.disposed(), 1)
  assert.ok(worker.logs.some((line) => /panicked at index\.rs:12/.test(line)), worker.logs.join('|'))
})

test('a file change after an exit starts a new server', async () => {
  const { mount, server, started, changeFiles } = setup()
  const worker = await mount()
  await bridge(worker, { type: 'ready' })
  server().exit('lid-lsp exited.')
  changeFiles()
  await tick()
  assert.deepEqual(started, [ROOT, ROOT])
})

// ── Status ───────────────────────────────────────────────────────────────────

test('starts lid-lsp on activation and shows its check summary', async () => {
  const { host, mount, server, started } = setup()
  await mount()
  await tick()
  assert.deepEqual(started, [ROOT])
  server().send('lid/checkSummary', { status: 'checked', errors: 2, warnings: 1, infos: 0, files: [] })
  await tick()
  assert.deepEqual(lastStatus(host), {
    id: 'lid-check',
    visible: true,
    text: 'LID: 2 errors, 1 warning',
    icon: 'error',
    tone: 'danger',
    tooltip: 'Press to run lidc check in a terminal.'
  })
})

test('a load error and no project come through the check summary', async () => {
  const { host, mount, server } = setup()
  await mount()
  await tick()
  server().send('lid/checkSummary', { status: 'loadError', errors: 1, warnings: 0, infos: 0, message: 'index.yaml: bad', files: [] })
  await tick()
  assert.equal((lastStatus(host) as { tooltip: string }).tooltip, 'index.yaml: bad')
  server().send('lid/checkSummary', { status: 'noProject', errors: 0, warnings: 0, infos: 0, files: [] })
  await tick()
  assert.deepEqual(lastStatus(host), { id: 'lid-check', visible: false })
})

test('hides the status item when the workspace is not a LID project', async () => {
  const { host, mount, started } = setup({ hasIndex: () => false })
  await mount()
  await tick()
  assert.deepEqual(started, [])
  assert.deepEqual(lastStatus(host), { id: 'lid-check', visible: false })
})

// ── What tells the server to reload ─────────────────────────────────────────

test('a burst of file changes sends one didChangeWatchedFiles for index.yaml', async () => {
  const { mount, server, changeFiles } = setup()
  await mount()
  await tick()
  changeFiles()
  changeFiles()
  changeFiles()
  await tick()
  assert.deepEqual(watchedFilesSent(server()), changed(1))
})

test('a save and an agent tool call tell the server to reload without touching the save', async () => {
  const { mount, server } = setup()
  const worker = await mount()
  await tick()
  const event = { workspaceId: WS, path: 'src/a.rs', text: 'fn main() {}' }
  assert.deepEqual(await worker.hooks.fire('editor.save.before', event), { kind: 'continue', event })
  await tick()
  await worker.hooks.fire('agent.tool.after', { agent: 'claude', workspaceId: WS, tool: 'Edit', input: {} })
  await tick()
  assert.deepEqual(watchedFilesSent(server()), changed(2))
})

const status = (state: 'working' | 'done' | 'blocked' | 'waiting') => ({ workspaceId: WS, paneKey: 'chat:s1', state, receivedAt: 1 })

for (const state of ['done', 'blocked', 'waiting'] as const) {
  test(`an agent stopping with status ${state} tells the server to reload`, async () => {
    const { mount, server } = setup()
    const worker = await mount()
    await tick()
    await worker.emit('agent.status.changed', status(state))
    await tick()
    assert.deepEqual(watchedFilesSent(server()), changed(1))
  })
}

test('an agent stopping in another workspace also tells the focused one to reload', async () => {
  // Agents in other worktrees of the same repository can change files this workspace shares.
  const { mount, server } = setup()
  const worker = await mount()
  await tick()
  await worker.emit('agent.status.changed', { ...status('done'), workspaceId: 'proj::/work/blog' })
  await tick()
  assert.deepEqual(watchedFilesSent(server()), changed(1))
})

test('agent status while working does not', async () => {
  const { mount, server } = setup()
  const worker = await mount()
  await tick()
  await worker.emit('agent.status.changed', status('working'))
  await tick()
  assert.deepEqual(watchedFilesSent(server()), [])
})

test('a burst of finished statuses sends one reload', async () => {
  const { mount, server } = setup()
  const worker = await mount()
  await tick()
  await worker.emit('agent.status.changed', status('done'))
  await worker.emit('agent.status.changed', status('done'))
  await worker.emit('agent.status.changed', status('done'))
  await tick()
  assert.deepEqual(watchedFilesSent(server()), changed(1))
})

test('a file change, a save, an agent tool call and an agent stop in one window send one reload', async () => {
  const { mount, server, changeFiles } = setup({ debounceMs: 30 })
  const worker = await mount()
  await new Promise((resolve) => setTimeout(resolve, 60))
  changeFiles()
  await worker.hooks.fire('editor.save.before', { workspaceId: WS, path: 'a.rs', text: '' })
  await worker.hooks.fire('agent.tool.after', { agent: 'claude', workspaceId: WS, tool: 'Edit', input: {} })
  await worker.emit('agent.status.changed', status('done'))
  await new Promise((resolve) => setTimeout(resolve, 10))
  assert.deepEqual(watchedFilesSent(server()), [], 'nothing before the window closes')
  await new Promise((resolve) => setTimeout(resolve, 60))
  assert.deepEqual(watchedFilesSent(server()), changed(1))
})

test('a reload is sent even when the watcher could not start', async () => {
  const { mount, server } = setup({ watch: () => { throw new Error('ENOSPC') } })
  const worker = await mount()
  await tick()
  await worker.hooks.fire('editor.save.before', { workspaceId: WS, path: 'a.rs', text: '' })
  await tick()
  assert.deepEqual(watchedFilesSent(server()), changed(1))
})

test('a save in a workspace that is not a LID project starts nothing and sends nothing', async () => {
  const { mount, started } = setup({ hasIndex: () => false })
  const worker = await mount()
  await worker.hooks.fire('editor.save.before', { workspaceId: WS, path: 'a.rs', text: '' })
  await tick()
  assert.deepEqual(started, [])
})

test('pressing the status item also tells the server to reload', async () => {
  const { mount, server } = setup({}, terminals().results)
  const worker = await mount()
  await tick()
  await worker.command('lid.check')
  await tick()
  assert.deepEqual(watchedFilesSent(server()), changed(1))
})

// ── Moving between workspaces ───────────────────────────────────────────────

test('moving to another LID workspace replaces the server and the watcher and reloads the page', async () => {
  const { host, mount, servers, started, watched, unwatched } = setup()
  const worker = await mount()
  await bridge(worker, { type: 'ready' })
  host.respond('workspace.readContext', blog.context)
  host.respond('workspace.list', blog.list)
  await worker.emit('workspace.changed', { context: null })
  await tick()
  assert.deepEqual(started, [ROOT, '/work/blog'])
  assert.equal(servers[0]!.disposed(), 1)
  assert.equal(servers[1]!.disposed(), 0)
  assert.deepEqual(watched, [ROOT, '/work/blog'])
  assert.deepEqual(unwatched, [ROOT])
  assert.deepEqual(worker.posts.at(-1), { event: 'navigator.changed', payload: { type: 'graphChanged' } })
  await bridge(worker, lsp(1, 'lid/graph', {}))
  assert.deepEqual(servers[0]!.requests, [])
  assert.deepEqual(servers[1]!.requests, [{ method: 'lid/graph', params: {} }])
})

test('moving to a workspace that is not a LID project stops the server and says why', async () => {
  const { host, mount, servers } = setup()
  const worker = await mount()
  await bridge(worker, { type: 'ready' })
  host.respond('workspace.readContext', null)
  await worker.emit('workspace.changed', { context: null })
  await tick()
  assert.equal(servers[0]!.disposed(), 1)
  assert.deepEqual(worker.posts.at(-1), {
    event: 'navigator.changed',
    payload: { type: 'serverUnavailable', message: 'Open a workspace to see its intent graph.' }
  })
  assert.deepEqual(lastStatus(host), { id: 'lid-check', visible: false })
})

test('moving to another LID workspace clears the previous workspace\'s check result', async () => {
  const { host, mount, servers } = setup()
  const worker = await mount()
  await tick()
  servers[0]!.send('lid/checkSummary', { status: 'checked', errors: 2, warnings: 1, infos: 0, files: [] })
  await tick()
  assert.equal((lastStatus(host) as { text: string }).text, 'LID: 2 errors, 1 warning')
  host.respond('workspace.readContext', blog.context)
  host.respond('workspace.list', blog.list)
  await worker.emit('workspace.changed', { context: null })
  await tick()
  assert.equal(servers.length, 2)
  assert.deepEqual(lastStatus(host), { id: 'lid-check', visible: false })
  servers[1]!.send('lid/checkSummary', { status: 'checked', errors: 0, warnings: 0, infos: 0, files: [] })
  await tick()
  assert.equal((lastStatus(host) as { text: string }).text, 'LID')
})

test('a server that finishes starting after focus moved away is stopped and not used', async () => {
  const slow = fakeServer()
  let finish: (result: StartResult) => void = () => undefined
  const { host, mount, started } = setup({
    startServer: async (root) => {
      started.push(root)
      if (root === ROOT) return new Promise<StartResult>((resolve) => { finish = resolve })
      return { kind: 'started', server: fakeServer().server }
    }
  })
  const worker = await mount()
  await tick()
  host.respond('workspace.readContext', blog.context)
  host.respond('workspace.list', blog.list)
  await worker.emit('workspace.changed', { context: null })
  await tick()
  const updates = host.callsOf('statusBar.update').length
  const posts = worker.posts.length
  finish({ kind: 'started', server: slow.server })
  await tick()
  assert.equal(slow.disposed(), 1)
  assert.deepEqual(started, [ROOT, '/work/blog'])
  slow.send('lid/checkSummary', { status: 'checked', errors: 3, warnings: 0, infos: 0, files: [] })
  slow.send('lid/graphChanged', {})
  await tick()
  assert.equal(host.callsOf('statusBar.update').length, updates)
  assert.equal(worker.posts.length, posts)
})

test('a stopped server no longer reaches the status bar or the page', async () => {
  const { host, mount, servers } = setup()
  const worker = await mount()
  await bridge(worker, { type: 'ready' })
  host.respond('workspace.readContext', blog.context)
  host.respond('workspace.list', blog.list)
  await worker.emit('workspace.changed', { context: null })
  await tick()
  const updates = host.callsOf('statusBar.update').length
  const posts = worker.posts.length
  servers[0]!.send('lid/checkSummary', { status: 'checked', errors: 9, warnings: 0, infos: 0, files: [] })
  servers[0]!.send('lid/graphChanged', {})
  servers[0]!.exit('lid-lsp exited.')
  await tick()
  assert.equal(host.callsOf('statusBar.update').length, updates)
  assert.equal(worker.posts.length, posts)
})

/** A workspace.list that answers `current()` at once, unless `holdNext()` was called: then the
 *  next call waits for the returned release function. */
function heldList(current: () => unknown) {
  let hold = false
  let release: () => void = () => undefined
  return {
    result: () => {
      if (!hold) return current()
      hold = false
      const answer = current()
      return new Promise((resolve) => { release = () => resolve(answer) })
    },
    holdNext: () => { hold = true },
    release: () => release()
  }
}

test('when workspace reads finish out of order, only the newest focus gets a server', async () => {
  let list: unknown = listed()
  const held = heldList(() => list)
  const { host, mount, started, servers } = setup({}, { 'workspace.list': held.result })
  const worker = await mount()
  await tick()
  assert.deepEqual(started, [ROOT])
  // A focus change whose read is slow (still shop), then one to blog that answers at once.
  // emit waits for the work it starts, so the held read is released before awaiting it.
  held.holdNext()
  const first = worker.emit('workspace.changed', { context: null })
  await tick()
  host.respond('workspace.readContext', blog.context)
  list = blog.list
  const second = worker.emit('workspace.changed', { context: null })
  await tick()
  held.release()
  await Promise.all([first, second])
  await tick()
  assert.deepEqual(started, [ROOT, '/work/blog'])
  assert.equal(servers[0]!.disposed(), 1)
  assert.equal(servers[1]!.disposed(), 0)
})

test('a slow page request that read the old focus does not restart the old workspace', async () => {
  let list: unknown = listed()
  const held = heldList(() => list)
  const { host, mount, started } = setup({}, { 'workspace.list': held.result })
  const worker = await mount()
  await tick()
  held.holdNext()
  const slow = bridge(worker, lsp(1, 'lid/graph', {}))
  await tick()
  host.respond('workspace.readContext', blog.context)
  list = blog.list
  const changing = worker.emit('workspace.changed', { context: null })
  await tick()
  held.release()
  await changing
  assert.deepEqual(await slow, { type: 'lspError', id: 1, message: 'The focused workspace changed.' })
  await tick()
  assert.deepEqual(started, [ROOT, '/work/blog'])
})

// ── Teardown and watching ───────────────────────────────────────────────────

test('deactivate stops the server and the watcher, and nothing reaches the status bar afterwards', async () => {
  const { host, mount, server, unwatched } = setup()
  const worker = await mount()
  await bridge(worker, { type: 'ready' })
  const fake = server()
  await worker.deactivate()
  assert.equal(fake.disposed(), 1)
  assert.deepEqual(unwatched, [ROOT])
  const before = host.callsOf('statusBar.update').length
  fake.send('lid/checkSummary', { status: 'checked', errors: 1, warnings: 0, infos: 0, files: [] })
  await tick()
  assert.equal(host.callsOf('statusBar.update').length, before)
})

test('a server still starting at teardown is stopped when it arrives', async () => {
  const slow = fakeServer()
  let finish: (result: StartResult) => void = () => undefined
  const { mount } = setup({ startServer: () => new Promise<StartResult>((resolve) => { finish = resolve }) })
  const worker = await mount()
  await tick()
  await worker.deactivate()
  finish({ kind: 'started', server: slow.server })
  await tick()
  assert.equal(slow.disposed(), 1)
})

test('a lost watcher is logged and re-armed the next time the page asks', async () => {
  const { mount, watched, loseWatcher } = setup()
  const worker = await mount()
  await bridge(worker, { type: 'ready' })
  assert.deepEqual(watched, [ROOT])
  loseWatcher()
  assert.ok(worker.logs.some((line) => /stopped watching/.test(line)), worker.logs.join('|'))
  await bridge(worker, { type: 'ready' })
  assert.deepEqual(watched, [ROOT, ROOT])
})

test('a watcher that cannot start is logged, retried, and does not stop the Navigator', async () => {
  let attempts = 0
  const { mount } = setup({ watch: () => { attempts += 1; throw new Error('ENOSPC: watch limit') } })
  const worker = await mount()
  assert.deepEqual(await bridge(worker, { type: 'ready' }), { type: 'graphChanged' })
  assert.ok(worker.logs.some((line) => /cannot watch .*ENOSPC/.test(line)), worker.logs.join('|'))
  const first = attempts
  await bridge(worker, { type: 'ready' })
  assert.equal(attempts, first + 1)
})

// ── The lidc check command ───────────────────────────────────────────────────

/** A host whose terminals behave like Orca's: `terminal.create` hands out `term_1`, `term_2`, …,
 *  `terminal.list` lists those still open in the workspace, and `terminal.close` closes one. */
function terminals() {
  let next = 0
  const open = new Map<string, string>()
  const closeByHand = (terminalId: string) => open.delete(terminalId)
  const results = {
    'terminal.create': ({ workspaceId }: { workspaceId: string }) => {
      const terminalId = `term_${++next}`
      open.set(terminalId, workspaceId)
      return { terminalId }
    },
    'terminal.list': ({ workspaceId }: { workspaceId: string }) => ({
      terminals: [...open].filter(([, ws]) => ws === workspaceId).map(([id]) => ({ id, title: 'lidc check' })),
      truncated: false
    }),
    'terminal.close': ({ terminalId }: { terminalId: string }) => {
      open.delete(terminalId)
      return { closed: true }
    },
    'terminal.focus': { focused: true }
  }
  return { results, open, closeByHand }
}

const CHECK = { title: 'lidc check', command: 'lidc check' }
const RUNNING = 'Running lidc check in a terminal.'

test('the status item command opens a terminal running lidc check and focuses it', async () => {
  const { results } = terminals()
  const { host, mount } = setup({}, results)
  const worker = await mount()
  assert.equal(await worker.command('lid.check'), RUNNING)
  assert.deepEqual(host.callsOf('terminal.create'), [{ workspaceId: WS, ...CHECK }])
  assert.deepEqual(host.callsOf('terminal.focus'), [{ terminalId: 'term_1' }])
  assert.deepEqual(host.callsOf('terminal.list'), [])
  assert.deepEqual(host.callsOf('terminal.close'), [])
  assert.deepEqual(host.refusals, [])
})

test('pressing again replaces the previous lidc check terminal instead of adding a tab', async () => {
  const { results, open } = terminals()
  const { host, mount } = setup({}, results)
  const worker = await mount()
  assert.equal(await worker.command('lid.check'), RUNNING)
  assert.equal(await worker.command('lid.check'), RUNNING)
  assert.deepEqual(host.callsOf('terminal.create'), [{ workspaceId: WS, ...CHECK }, { workspaceId: WS, ...CHECK }])
  assert.deepEqual(host.callsOf('terminal.list'), [{ workspaceId: WS }])
  assert.deepEqual(host.callsOf('terminal.close'), [{ terminalId: 'term_1' }])
  assert.deepEqual(host.callsOf('terminal.focus'), [{ terminalId: 'term_1' }, { terminalId: 'term_2' }])
  assert.deepEqual([...open.keys()], ['term_2'])
  assert.deepEqual(host.refusals, [])
})

test('each workspace keeps its own lidc check terminal', async () => {
  const BLOG = 'proj::/work/blog'
  const { results, open } = terminals()
  const { host, mount } = setup({}, results)
  const worker = await mount()
  const focus = (workspaceId: string, path: string) => {
    host.respond('workspace.readContext', { ...focused, workspaceId })
    host.respond('workspace.list', {
      workspaces: [{ id: workspaceId, kind: 'folder', name: 'x', path, branch: null, hostId: 'local' }],
      truncated: false
    })
  }
  await worker.command('lid.check') // shop: term_1
  focus(BLOG, '/work/blog')
  await worker.command('lid.check') // blog: term_2
  focus(WS, ROOT)
  await worker.command('lid.check') // shop: term_3 replaces term_1
  assert.deepEqual(host.callsOf('terminal.close'), [{ terminalId: 'term_1' }])
  assert.deepEqual([...open.keys()].sort(), ['term_2', 'term_3'])
  assert.deepEqual(host.refusals, [])
})

test('a terminal closed by hand is not closed again', async () => {
  const { results, closeByHand } = terminals()
  const { host, mount } = setup({}, results)
  const worker = await mount()
  await worker.command('lid.check')
  closeByHand('term_1')
  assert.equal(await worker.command('lid.check'), RUNNING)
  assert.deepEqual(host.callsOf('terminal.close'), [])
  assert.equal(host.callsOf('terminal.create').length, 2)
})

test('a terminal missing from a truncated list counts as gone', async () => {
  const { results } = terminals()
  const { host, mount } = setup({}, { ...results, 'terminal.list': { terminals: [], truncated: true } })
  const worker = await mount()
  await worker.command('lid.check')
  assert.equal(await worker.command('lid.check'), RUNNING)
  assert.deepEqual(host.callsOf('terminal.close'), [])
  assert.equal(host.callsOf('terminal.create').length, 2)
})

test('a failed close still opens the new terminal and is logged', async () => {
  const { results } = terminals()
  const { host, mount } = setup({}, {
    ...results,
    'terminal.close': () => { throw hostError('action_failed', 'not yours') }
  })
  const worker = await mount()
  await worker.command('lid.check')
  assert.equal(await worker.command('lid.check'), RUNNING)
  assert.deepEqual(host.callsOf('terminal.focus').at(-1), { terminalId: 'term_2' })
  assert.ok(
    worker.logs.some((line) => line.startsWith('LID: could not replace the lidc check terminal:')),
    `logs: ${JSON.stringify(worker.logs)}`
  )
})

test('an Orca without terminal.list still opens a terminal on every press', async () => {
  const { results } = terminals()
  const { host, mount } = setup({}, {
    ...results,
    'terminal.list': () => { throw hostError('unknown_method') }
  })
  const worker = await mount()
  await worker.command('lid.check')
  assert.equal(await worker.command('lid.check'), RUNNING)
  assert.equal(host.callsOf('terminal.create').length, 2)
  assert.deepEqual(host.callsOf('terminal.close'), [])
})

test('a focus that fails or does not move the window does not fail the command', async () => {
  for (const focus of [() => { throw hostError('action_failed') }, { focused: false }]) {
    const { results } = terminals()
    const { host, mount } = setup({}, { ...results, 'terminal.focus': focus })
    const worker = await mount()
    assert.equal(await worker.command('lid.check'), RUNNING)
    assert.equal(host.callsOf('terminal.create').length, 1)
  }
})

test('two quick presses still leave a single lidc check terminal', async () => {
  const { results, open } = terminals()
  const { host, mount } = setup({}, results)
  const worker = await mount()
  assert.deepEqual(await Promise.all([worker.command('lid.check'), worker.command('lid.check')]), [RUNNING, RUNNING])
  const order = host.calls.map((c) => c.method).filter((m) => m === 'terminal.create' || m === 'terminal.close')
  assert.deepEqual(order, ['terminal.create', 'terminal.close', 'terminal.create'])
  assert.deepEqual([...open.keys()], ['term_2'])
  assert.deepEqual(host.refusals, [])
})

test('a press after a failed press still runs', async () => {
  const { results } = terminals()
  let fail = true
  const { host, mount } = setup({}, {
    ...results,
    'terminal.create': (params: { workspaceId: string }) => {
      if (fail) {
        fail = false
        throw hostError('action_failed', 'no pty')
      }
      return results['terminal.create'](params)
    }
  })
  const worker = await mount()
  await assert.rejects(worker.command('lid.check'))
  assert.equal(await worker.command('lid.check'), RUNNING)
  assert.deepEqual(host.callsOf('terminal.list'), [])
  assert.deepEqual(host.callsOf('terminal.focus'), [{ terminalId: 'term_1' }])
})

test('the command explains itself when there is nothing to check', async () => {
  const { host, mount } = setup({ hasIndex: () => false })
  const worker = await mount()
  assert.equal(
    await worker.command('lid.check'),
    'shop has no docs/arrows/index.yaml. Run `lidc init` to start a LID project.'
  )
  assert.deepEqual(host.callsOf('terminal.create'), [])
})


test('insideWorkspace', () => {
  assert.equal(insideWorkspace('/w', '/w/docs/a.md'), 'docs/a.md')
  assert.equal(insideWorkspace('/w', 'docs/a.md'), 'docs/a.md')
  assert.equal(insideWorkspace('/w', '/w/..notes.md'), '..notes.md')
  assert.equal(insideWorkspace('/w', '/w/docs/../../x'), undefined)
  assert.equal(insideWorkspace('/w', '/w/..'), undefined)
  assert.equal(insideWorkspace('/w', '/w'), undefined)
  assert.equal(insideWorkspace('/w', '/wx/a.md'), undefined)
})
