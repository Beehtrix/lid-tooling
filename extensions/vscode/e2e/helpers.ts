// Shared helpers for the end-to-end suites. Everything here goes through
// the public VS Code API, so a test sees what a user's editor would see.

import * as assert from 'assert';
import * as path from 'path';

import * as vscode from 'vscode';

export const EXTENSION_ID = 'lid-tools.lid';

export function workspaceRoot(): string {
    const folder = vscode.workspace.workspaceFolders?.[0];
    assert.ok(folder, 'a workspace folder must be open');
    return folder.uri.fsPath;
}

export function uri(rel: string): vscode.Uri {
    return vscode.Uri.file(path.join(workspaceRoot(), rel));
}

/** Activate the extension. Resolves once the server start was attempted, even if it failed. */
export async function activateExtension(): Promise<void> {
    const ext = vscode.extensions.getExtension(EXTENSION_ID);
    assert.ok(ext, `extension ${EXTENSION_ID} must be installed`);
    await ext.activate();
}

export async function open(rel: string): Promise<vscode.TextEditor> {
    const doc = await vscode.workspace.openTextDocument(uri(rel));
    return vscode.window.showTextDocument(doc);
}

/** Position of the `nth` occurrence (0-based) of `needle` in a document. */
export function positionOf(doc: vscode.TextDocument, needle: string, nth = 0): vscode.Position {
    const text = doc.getText();
    let at = -1;
    for (let i = 0; i <= nth; i++) {
        at = text.indexOf(needle, at + 1);
        assert.ok(at >= 0, `\`${needle}\` occurrence ${nth} not found in ${doc.uri.fsPath}`);
    }
    return doc.positionAt(at);
}

/** Poll `probe` until it returns a truthy value or `timeoutMs` passes. */
export async function waitFor<T>(
    what: string,
    probe: () => T | undefined | Promise<T | undefined>,
    timeoutMs = 15_000,
): Promise<T> {
    const deadline = Date.now() + timeoutMs;
    let last: T | undefined;
    while (Date.now() < deadline) {
        last = await probe();
        if (last) {
            return last;
        }
        await sleep(200);
    }
    assert.fail(`timed out after ${timeoutMs} ms waiting for ${what} (last: ${JSON.stringify(last)})`);
}

export function sleep(ms: number): Promise<void> {
    return new Promise((r) => setTimeout(r, ms));
}

/** Diagnostics the LID server published for `rel`. */
export function lidDiagnostics(rel: string): vscode.Diagnostic[] {
    return vscode.languages.getDiagnostics(uri(rel)).filter((d) => d.source?.startsWith('lid'));
}

export function hoverText(hovers: vscode.Hover[]): string {
    return hovers
        .flatMap((h) => h.contents)
        .map((c) => (typeof c === 'string' ? c : 'value' in c ? c.value : ''))
        .join('\n');
}
