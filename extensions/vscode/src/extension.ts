// VS Code entry point for the LID extension.
//
// On activation we spawn the `lid-lsp` binary, connect it to the
// editor via `vscode-languageclient`, install a status-bar indicator
// for server state, and register a couple of commands for the user
// to interact with the server.

import * as fs from 'fs';
import * as path from 'path';

import * as vscode from 'vscode';
import {
    Executable,
    LanguageClient,
    LanguageClientOptions,
    ServerOptions,
    State,
    TransportKind,
} from 'vscode-languageclient/node';

import { CheckSummary, formatSummary, statusBarText } from './lib/check-summary';
import { CODE_PATTERN } from './lib/code-extensions';
import { NavigatorPanel, NavigatorPanelSerializer } from './navigator';

const COMMAND_INIT_PROJECT = 'lid.initProject';
const COMMAND_RESTART_SERVER = 'lid.restartServer';
const COMMAND_SHOW_OUTPUT = 'lid.showOutputChannel';
const COMMAND_SHOW_NAVIGATOR = 'lid.showIntentNavigator';
// Internal (not contributed): runs a citation-count lens. The server sends
// `editor.action.showReferences` with LSP JSON arguments, which VS Code's
// command rejects; this converts them first.
const COMMAND_SHOW_REFERENCES = 'lid.showReferences';
const SERVER_SHOW_REFERENCES = 'editor.action.showReferences';
const COMMAND_SHOW_PROBLEMS = 'workbench.actions.view.problems';

let client: LanguageClient | undefined;
let statusBarItem: vscode.StatusBarItem | undefined;
/** The server's last `lid/checkSummary`, while it runs. */
let checkSummary: CheckSummary | undefined;

/** What `activate` returns; tests read the status bar through it. */
export interface LidExtensionApi {
    statusText(): string;
    /** The command a click on the status item runs. */
    statusCommand(): string | undefined;
}

export async function activate(context: vscode.ExtensionContext): Promise<LidExtensionApi> {
    statusBarItem = vscode.window.createStatusBarItem(
        vscode.StatusBarAlignment.Right,
        100,
    );
    statusBarItem.command = COMMAND_SHOW_OUTPUT;
    statusBarItem.tooltip = 'Click to show the LID output channel';
    statusBarItem.text = '$(sync~spin) LID: starting…';
    statusBarItem.show();
    context.subscriptions.push(statusBarItem);

    context.subscriptions.push(
        vscode.commands.registerCommand(COMMAND_INIT_PROJECT, () => {
            void cmdInitProject(context);
        }),
        vscode.commands.registerCommand(COMMAND_SHOW_OUTPUT, () => {
            client?.outputChannel.show(true);
        }),
        vscode.commands.registerCommand(COMMAND_RESTART_SERVER, async () => {
            if (client === undefined) {
                vscode.window.showInformationMessage(
                    'LID: server is not running; reload the window to start it.',
                );
                return;
            }
            setStatusStarting();
            try {
                await client.restart();
                setStatusReady();
            } catch (err) {
                setStatusError(err);
            }
        }),
        vscode.commands.registerCommand(COMMAND_SHOW_REFERENCES, showReferences),
        vscode.commands.registerCommand(COMMAND_SHOW_NAVIGATOR, () => {
            const activeUri = vscode.window.activeTextEditor?.document.uri;
            const folder = activeUri
                ? vscode.workspace.getWorkspaceFolder(activeUri)
                : vscode.workspace.workspaceFolders?.[0];
            const wsRoot = folder?.uri.fsPath;
            if (!wsRoot) {
                vscode.window.showWarningMessage(
                    'LID: open a workspace folder first.',
                );
                return;
            }
            // Walk upward from the active file to find the nearest ancestor
            // that contains docs/arrows/index.yaml (the LID project root).
            // This handles sub-projects that live inside a workspace root.
            const startDir = activeUri ? path.dirname(activeUri.fsPath) : wsRoot;
            const projectRoot = findLidProjectRoot(startDir, wsRoot) ?? wsRoot;
            NavigatorPanel.createOrShow(context.extensionUri, projectRoot, () => client);
        }),
    );

    vscode.window.registerWebviewPanelSerializer(
        'lid.intentNavigator',
        new NavigatorPanelSerializer(context.extensionUri, () => client),
    );

    await startServer(context);
    return {
        statusText: () => statusBarItem?.text ?? '',
        statusCommand: () => {
            const c = statusBarItem?.command;
            return typeof c === 'string' ? c : c?.command;
        },
    };
}

export function deactivate(): Thenable<void> | undefined {
    statusBarItem?.dispose();
    statusBarItem = undefined;
    return client?.stop();
}

async function cmdInitProject(context: vscode.ExtensionContext): Promise<void> {
    // Resolve target workspace folder.
    const folders = vscode.workspace.workspaceFolders;
    if (!folders || folders.length === 0) {
        void vscode.window.showWarningMessage('LID: open a folder first to initialize a project.');
        return;
    }
    let wsRoot: string;
    if (folders.length === 1) {
        wsRoot = folders[0].uri.fsPath;
    } else {
        const picked = await vscode.window.showQuickPick(
            folders.map((f) => ({ label: f.name, description: f.uri.fsPath, fsPath: f.uri.fsPath })),
            { placeHolder: 'Select workspace folder to initialize' },
        );
        if (!picked) { return; }
        wsRoot = picked.fsPath;
    }

    // Guard: already a LID project?
    const indexUri = vscode.Uri.joinPath(vscode.Uri.file(wsRoot), 'docs', 'arrows', 'index.yaml');
    try {
        await vscode.workspace.fs.stat(indexUri);
        void vscode.window.showWarningMessage(
            'LID: docs/arrows/index.yaml already exists — this looks like an existing LID project.',
        );
        return;
    } catch {
        // expected: file does not exist yet
    }

    // Ask for the first segment name.
    const segment = await vscode.window.showInputBox({
        title: 'Initialize LID Project',
        prompt: 'Name of the first segment',
        value: 'core',
        validateInput: (v) =>
            /^[a-z]([a-z0-9-]*[a-z0-9])?$/.test(v.trim())
                ? undefined
                : 'Start with a lowercase letter; then lowercase letters, digits and hyphens, not ending with a hyphen',
    });
    if (!segment) { return; }
    const seg = segment.trim();

    // Create the same scaffold as `lidc init`: index.yaml, an arrow doc whose
    // References point at the intent files, and the intent files themselves.
    const base = vscode.Uri.file(wsRoot);
    const arrowsSegDir = vscode.Uri.joinPath(base, 'docs', 'arrows', seg);
    const intentSegDir = vscode.Uri.joinPath(base, 'docs', 'intent', seg);
    const intentPrefix = `docs/intent/${seg}/${seg}`;
    const write = (uri: vscode.Uri, text: string) => vscode.workspace.fs.writeFile(uri, Buffer.from(text));

    try {
        await vscode.workspace.fs.createDirectory(arrowsSegDir);
        await vscode.workspace.fs.createDirectory(intentSegDir);

        await write(
            indexUri,
            `schema_version: 2\narrows:\n  ${seg}:\n    status: UNMAPPED\n    detail: ${seg}/overview.md\n`,
        );
        await write(
            vscode.Uri.joinPath(arrowsSegDir, 'overview.md'),
            `# ${seg.replace(/-/g, ' ')}\n\n## Overview\n\n<!-- Describe the ${seg} segment here. -->\n\n` +
                `## References\n\n### LLD\n- \`${intentPrefix}-design.md\`\n\n### EARS\n- \`${intentPrefix}-specs.md\`\n`,
        );
        await write(
            vscode.Uri.joinPath(intentSegDir, `${seg}-specs.md`),
            `---\nprefix: ${seg.toUpperCase()}\n---\n\n# ${seg} specs\n`,
        );
        await write(
            vscode.Uri.joinPath(intentSegDir, `${seg}-design.md`),
            `# ${seg} design\n\n## Overview\n\n<!-- Describe the design for ${seg} here. -->\n\n## Decisions & Alternatives\n\n| Decision | Chosen | Alternatives | Rationale |\n| --- | --- | --- | --- |\n`,
        );
    } catch (err) {
        void vscode.window.showErrorMessage(`LID: failed to initialize project — ${formatError(err)}`);
        return;
    }

    const action = await vscode.window.showInformationMessage(
        `LID project initialized with segment '${seg}'.`,
        'Open Intent Navigator',
    );
    if (action === 'Open Intent Navigator') {
        NavigatorPanel.createOrShow(context.extensionUri, wsRoot, () => client);
    }
}

async function startServer(context: vscode.ExtensionContext): Promise<void> {
    const serverPath = resolveServerPath(context);
    const executable: Executable = {
        command: serverPath,
        transport: TransportKind.stdio,
    };
    const serverOptions: ServerOptions = {
        run: executable,
        debug: executable,
    };

    const clientOptions: LanguageClientOptions = {
        documentSelector: [
            // Languages that carry `@spec` citations. These also catch
            // extensions outside CODE_EXTENSIONS that VS Code maps to them
            // (`.cc`, `.pyi`, …); the server ignores files without citations.
            { scheme: 'file', language: 'rust' },
            { scheme: 'file', language: 'typescript' },
            { scheme: 'file', language: 'typescriptreact' },
            { scheme: 'file', language: 'javascript' },
            { scheme: 'file', language: 'javascriptreact' },
            { scheme: 'file', language: 'python' },
            { scheme: 'file', language: 'go' },
            { scheme: 'file', language: 'java' },
            { scheme: 'file', language: 'scala' },
            { scheme: 'file', language: 'csharp' },
            { scheme: 'file', language: 'ruby' },
            { scheme: 'file', language: 'cpp' },
            { scheme: 'file', language: 'c' },
            // Every extension `lidc` counts as code, whatever language ID the
            // file has (none, plain text, or one another extension sets).
            // Mirrors `comment_syntax_for` in crates/lid-core/src/parse/source.rs;
            // code-extensions.test.ts checks the two agree.
            { scheme: 'file', pattern: CODE_PATTERN },
            // YAML eval cases, which `lidc` counts as tests.
            { scheme: 'file', pattern: '**/evals/**/*.{yaml,yml}' },
            // LID artifact files.
            { scheme: 'file', pattern: '**/docs/intent/**/*.md' },
            { scheme: 'file', pattern: '**/docs/arrows/**/*.md' },
            { scheme: 'file', pattern: '**/docs/arrows/index.yaml' },
            { scheme: 'file', pattern: '**/docs/high-level-design.md' },
        ],
        outputChannelName: 'LID',
        // Ask for `lid/checkSummary`, the result of the last full check.
        initializationOptions: { checkSummary: true },
        middleware: {
            provideCodeLenses: async (document, token, next) => {
                const lenses = await next(document, token);
                for (const lens of lenses ?? []) {
                    if (lens.command?.command === SERVER_SHOW_REFERENCES) {
                        lens.command.command = COMMAND_SHOW_REFERENCES;
                    }
                }
                return lenses;
            },
        },
    };

    client = new LanguageClient('lid', 'LID', serverOptions, clientOptions);
    // Before `start`: the first summary follows `initialized` at once, and
    // the server does not resend an unchanged one.
    client.onNotification('lid/checkSummary', (summary: CheckSummary) => {
        checkSummary = summary;
        showSummary();
    });
    // Also before `start`, so it is in place for the first reload's
    // notification and stays registered across restarts.
    client.onNotification('lid/graphChanged', () => {
        NavigatorPanel.currentPanel?.graphChanged();
    });
    client.onDidChangeState((event) => {
        // An open Navigator learns whether it can reach the server now.
        NavigatorPanel.currentPanel?.serverStateChanged();
        switch (event.newState) {
            case State.Running:
                setStatusReady();
                break;
            case State.Starting:
                setStatusStarting();
                break;
            case State.Stopped:
                setStatusStopped();
                break;
        }
    });

    try {
        await client.start();
    } catch (err) {
        setStatusError(err);
        vscode.window.showErrorMessage(
            `LID: failed to start lid-lsp (\`${serverPath}\`): ${formatError(err)}. ` +
                'Set `lid.serverPath` or install `lid-lsp` on PATH.',
        );
        client = undefined;
        NavigatorPanel.currentPanel?.serverStateChanged();
    }
}

function resolveServerPath(context: vscode.ExtensionContext): string {
    const configured = vscode.workspace
        .getConfiguration('lid')
        .get<string>('serverPath');
    if (configured !== undefined && configured.trim() !== '') {
        return configured.trim();
    }

    const exe = process.platform === 'win32' ? 'lid-lsp.exe' : 'lid-lsp';
    const bundled = path.join(context.extensionPath, 'server', exe);
    if (fs.existsSync(bundled)) {
        return bundled;
    }

    // Last resort: assume the user installed `lid-lsp` on PATH. If
    // that's wrong, the `client.start()` call throws and we surface
    // a clear error message above.
    return 'lid-lsp';
}

function setStatusStarting(): void {
    checkSummary = undefined;
    if (statusBarItem !== undefined) {
        statusBarItem.text = '$(sync~spin) LID: starting…';
        statusBarItem.tooltip = 'Click to show the LID output channel';
        statusBarItem.command = COMMAND_SHOW_OUTPUT;
        statusBarItem.backgroundColor = undefined;
    }
}

function setStatusReady(): void {
    if (statusBarItem === undefined) {
        return;
    }
    statusBarItem.backgroundColor = undefined;
    if (checkSummary !== undefined) {
        showSummary();
        return;
    }
    // The check mark is for a clean check only: until the first summary,
    // say nothing about findings.
    statusBarItem.text = 'LID';
    statusBarItem.tooltip = 'Waiting for the first check';
    statusBarItem.command = COMMAND_SHOW_OUTPUT;
}

/** Show the last check summary; a click opens the Problems panel. */
function showSummary(): void {
    if (statusBarItem === undefined || checkSummary === undefined) {
        return;
    }
    const t = formatSummary(checkSummary);
    statusBarItem.text = statusBarText(t);
    statusBarItem.tooltip = t.tooltip;
    statusBarItem.command = COMMAND_SHOW_PROBLEMS;
    statusBarItem.backgroundColor = undefined;
}

function setStatusStopped(): void {
    checkSummary = undefined;
    if (statusBarItem !== undefined) {
        statusBarItem.command = COMMAND_SHOW_OUTPUT;
        statusBarItem.tooltip = 'LID server stopped. Click to show the output channel.';
        statusBarItem.text = '$(circle-slash) LID: stopped';
        statusBarItem.backgroundColor = new vscode.ThemeColor(
            'statusBarItem.warningBackground',
        );
    }
}

function setStatusError(err: unknown): void {
    checkSummary = undefined;
    if (statusBarItem !== undefined) {
        statusBarItem.command = COMMAND_SHOW_OUTPUT;
        statusBarItem.text = '$(error) LID: error';
        statusBarItem.backgroundColor = new vscode.ThemeColor(
            'statusBarItem.errorBackground',
        );
        statusBarItem.tooltip = `LID: ${formatError(err)}. Click to view output.`;
    }
}

function formatError(err: unknown): string {
    if (err instanceof Error) {
        return err.message;
    }
    return String(err);
}

// Walk upward from startDir (inclusive) to stopDir (inclusive), returning the
// first directory that contains docs/arrows/index.yaml. Returns undefined if
// no such ancestor exists within the bounds.
function findLidProjectRoot(startDir: string, stopDir: string): string | undefined {
    let dir = startDir;
    while (true) {
        if (fs.existsSync(path.join(dir, 'docs', 'arrows', 'index.yaml'))) {
            return dir;
        }
        if (dir === stopDir || dir === path.dirname(dir)) {
            return undefined;
        }
        dir = path.dirname(dir);
    }
}

/** Open the references a citation-count lens carries (LSP JSON arguments). */
async function showReferences(uri: string, position: unknown, locations: unknown[]): Promise<void> {
    if (!client) {
        return;
    }
    const c = client.protocol2CodeConverter;
    await vscode.commands.executeCommand(
        SERVER_SHOW_REFERENCES,
        c.asUri(uri),
        c.asPosition(position as Parameters<typeof c.asPosition>[0]),
        (locations ?? []).map((l) => c.asLocation(l as Parameters<typeof c.asLocation>[0])),
    );
}
