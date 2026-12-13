// WebView panel hosting the Intent Navigator page (extensions/navigator-ui,
// copied to media/navigator.js at build time).
//
// The host only relays: the page asks `lid-lsp` for the graph (`lid/graph`)
// and sends edits as `workspace/executeCommand`; the host forwards both to the
// running language client and posts the answer back. The server's
// `lid/graphChanged` notification tells the page to re-request the graph.
// See extensions/navigator-ui/README.md for the envelope.

import * as crypto from 'crypto';

import * as vscode from 'vscode';
import {
    ExecuteCommandRequest,
    type ExecuteCommandParams,
    type LanguageClient,
    State,
} from 'vscode-languageclient/node';

import { type HostMessage, relay, syncMessage } from './lib/navigator-relay';
import { navigatorShell } from './lib/navigator-shell';

const VIEW_TYPE = 'lid.intentNavigator';

/** The running language client, if any. A getter: the client changes on restart. */
export type ClientGetter = () => LanguageClient | undefined;

type PageMessage =
    | { type: 'lsp'; id: number; method: string; params: unknown }
    | { type: 'openFile'; path: string; line?: number }
    | { type: 'ready' };

// ── NavigatorPanel ────────────────────────────────────────────────────────────

export class NavigatorPanel {
    public static currentPanel: NavigatorPanel | undefined;

    private readonly _panel: vscode.WebviewPanel;
    private readonly _client: ClientGetter;
    private readonly _disposables: vscode.Disposable[] = [];
    /** Set once the panel closes: replies still in flight are dropped. */
    private _disposed = false;
    /** Set once the page has said `ready`; nothing is posted before. */
    private _pageReady = false;

    // ── Public factory methods ──────────────────────────────────────────────

    public static createOrShow(extensionUri: vscode.Uri, projectRoot: string, client: ClientGetter): void {
        const column = vscode.window.activeTextEditor
            ? vscode.ViewColumn.Beside
            : vscode.ViewColumn.One;

        if (NavigatorPanel.currentPanel) {
            NavigatorPanel.currentPanel._panel.reveal(column);
            return;
        }

        const panel = vscode.window.createWebviewPanel(
            VIEW_TYPE,
            'LID Intent Navigator',
            column,
            webviewOptions(extensionUri),
        );
        NavigatorPanel.currentPanel = new NavigatorPanel(panel, extensionUri, projectRoot, client);
    }

    public static revive(
        panel: vscode.WebviewPanel,
        extensionUri: vscode.Uri,
        projectRoot: string,
        client: ClientGetter,
    ): void {
        NavigatorPanel.currentPanel = new NavigatorPanel(panel, extensionUri, projectRoot, client);
    }

    // ── Constructor ─────────────────────────────────────────────────────────

    private constructor(
        panel: vscode.WebviewPanel,
        extensionUri: vscode.Uri,
        projectRoot: string,
        client: ClientGetter,
    ) {
        this._panel = panel;
        this._client = client;

        this._panel.webview.options = webviewOptions(extensionUri);
        this._panel.webview.html = buildHtml(extensionUri, this._panel.webview, projectRoot);
        this._panel.onDidDispose(() => this.dispose(), null, this._disposables);
        this._panel.webview.onDidReceiveMessage(
            (msg: PageMessage) => this._onPageMessage(msg),
            null,
            this._disposables,
        );
    }

    // ── Called by extension.ts ──────────────────────────────────────────────

    /** The server sent `lid/graphChanged`. */
    public graphChanged(): void {
        if (this._pageReady) {
            this._post({ type: 'graphChanged' });
        }
    }

    /** The client changed state (started, restarted, stopped): tell the page what it can do now. */
    public serverStateChanged(): void {
        if (this._pageReady) {
            this._sync();
        }
    }

    // ── Page messages ───────────────────────────────────────────────────────

    private _onPageMessage(msg: PageMessage): void {
        switch (msg.type) {
            case 'ready':
                this._pageReady = true;
                this._sync();
                return;
            case 'openFile':
                this._openFile(msg.path, msg.line);
                return;
            case 'lsp':
                void this._forward(msg.id, msg.method, msg.params);
                return;
        }
    }

    /**
     * Tell the page whether it can reach a Navigator-capable server: if so it
     * gets `graphChanged` and fetches the graph. While the client is still
     * starting, wait for its state change.
     */
    private _sync(): void {
        const client = this._client();
        const msg = syncMessage(client && {
            starting: client.state === State.Starting,
            running: client.isRunning(),
            initializeResult: client.initializeResult,
        });
        if (msg !== undefined) {
            this._post(msg);
        }
    }

    private async _forward(id: number, method: string, params: unknown): Promise<void> {
        const client = this._client();
        this._post(await relay(id, method, params, client && {
            isRunning: () => client.isRunning(),
            sendRequest: (m: string, p: unknown) => m === 'workspace/executeCommand'
                ? client.sendRequest(ExecuteCommandRequest.type, p as ExecuteCommandParams)
                : client.sendRequest(m, p),
        }));
    }

    private _openFile(docPath: string, line?: number): void {
        void Promise.resolve(vscode.workspace.openTextDocument(docPath))
            .then((doc) => vscode.window.showTextDocument(doc, vscode.ViewColumn.One))
            .then((editor) => {
                if (line !== undefined && line > 0) {
                    const pos = new vscode.Position(line - 1, 0);
                    editor.revealRange(
                        new vscode.Range(pos, pos),
                        vscode.TextEditorRevealType.InCenter,
                    );
                    editor.selection = new vscode.Selection(pos, pos);
                }
            })
            .catch((err: unknown) => {
                void vscode.window.showErrorMessage(
                    `LID Navigator: could not open ${docPath} — ${String(err)}`,
                );
            });
    }

    private _post(message: HostMessage): void {
        if (this._disposed) {
            return;
        }
        void this._panel.webview.postMessage(message);
    }

    // ── Lifecycle ───────────────────────────────────────────────────────────

    public dispose(): void {
        if (this._disposed) {
            return;
        }
        this._disposed = true;
        NavigatorPanel.currentPanel = undefined;
        this._panel.dispose();
        for (const d of this._disposables) {
            d.dispose();
        }
        this._disposables.length = 0;
    }
}

// ── Serializer ────────────────────────────────────────────────────────────────

export class NavigatorPanelSerializer implements vscode.WebviewPanelSerializer {
    constructor(
        private readonly _extensionUri: vscode.Uri,
        private readonly _client: ClientGetter,
    ) {}

    async deserializeWebviewPanel(panel: vscode.WebviewPanel, _state: unknown): Promise<void> {
        const workspaceRoot = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
        if (!workspaceRoot) {
            panel.dispose();
            return;
        }
        NavigatorPanel.revive(panel, this._extensionUri, workspaceRoot, this._client);
    }
}

// ── HTML shell ────────────────────────────────────────────────────────────────

function webviewOptions(
    extensionUri: vscode.Uri,
): vscode.WebviewOptions & vscode.WebviewPanelOptions {
    return {
        enableScripts: true,
        retainContextWhenHidden: true,
        localResourceRoots: [vscode.Uri.joinPath(extensionUri, 'media')],
    };
}

function buildHtml(extensionUri: vscode.Uri, webview: vscode.Webview, projectRoot: string): string {
    const scriptUri = webview.asWebviewUri(
        vscode.Uri.joinPath(extensionUri, 'media', 'navigator.js'),
    );
    return navigatorShell({
        scriptSrc: scriptUri.toString(),
        nonce: crypto.randomBytes(16).toString('hex'),
        root: vscode.Uri.file(projectRoot).toString(),
    });
}
