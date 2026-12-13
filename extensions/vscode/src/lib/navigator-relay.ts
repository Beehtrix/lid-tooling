// The decisions of the Navigator host, without the VS Code API: which page
// requests reach the language server, and what the page is told about the
// server's state. navigator.ts wires these to the webview and the client.

import { NAVIGATOR_LSP_METHODS, type InitializeResultLike, supportsNavigator } from './navigator-shell';

export const SERVER_UNSUPPORTED =
    'This lid-lsp does not support the Navigator; update it or clear lid.serverPath';
export const SERVER_NOT_RUNNING =
    'The LID language server is not running. Check the LID output channel, or run "LID: Restart LID Server".';

export type HostMessage =
    | { type: 'lspResult'; id: number; result: unknown }
    | { type: 'lspError'; id: number; message: string }
    | { type: 'graphChanged' }
    | { type: 'serverUnavailable'; message: string };

/** The part of the language client the relay uses. */
export interface RelayClient {
    isRunning(): boolean;
    sendRequest(method: string, params: unknown): Promise<unknown>;
}

/** Forward one page request to the server; the answer is what the page is sent. */
export async function relay(
    id: number,
    method: string,
    params: unknown,
    client: RelayClient | undefined,
): Promise<HostMessage> {
    if (!NAVIGATOR_LSP_METHODS.has(method)) {
        return { type: 'lspError', id, message: `LID Navigator: ${method} is not allowed` };
    }
    if (client === undefined || !client.isRunning()) {
        return { type: 'lspError', id, message: SERVER_NOT_RUNNING };
    }
    try {
        const result = await client.sendRequest(method, params);
        return { type: 'lspResult', id, result: result ?? null };
    } catch (err) {
        return { type: 'lspError', id, message: err instanceof Error ? err.message : String(err) };
    }
}

export interface SyncClient {
    starting: boolean;
    running: boolean;
    initializeResult: InitializeResultLike | undefined;
}

/**
 * What to tell the page about the server: `graphChanged` (fetch the graph) or
 * `serverUnavailable`. Nothing while the client is still starting — its state
 * change syncs again.
 */
export function syncMessage(client: SyncClient | undefined): HostMessage | undefined {
    if (client?.starting) {
        return undefined;
    }
    if (client === undefined || !client.running) {
        return { type: 'serverUnavailable', message: SERVER_NOT_RUNNING };
    }
    if (!supportsNavigator(client.initializeResult)) {
        return { type: 'serverUnavailable', message: SERVER_UNSUPPORTED };
    }
    return { type: 'graphChanged' };
}
