// "LID: Initialize Project — Scaffold a new LID project in the workspace."
// Runs in an empty workspace. The input box and the follow-up prompt are
// answered by stubbing the window API the extension calls (the extension
// shares this `vscode` module instance with the tests).

import * as assert from 'assert';
import * as cp from 'child_process';
import * as fs from 'fs';
import * as path from 'path';

import * as vscode from 'vscode';

import { EXTENSION_ID, uri, waitFor, workspaceRoot } from '../helpers';

async function exists(rel: string): Promise<boolean> {
    try {
        await vscode.workspace.fs.stat(uri(rel));
        return true;
    } catch {
        return false;
    }
}

suite('initialize project', () => {
    const win = vscode.window as unknown as Record<string, unknown>;
    const saved: Record<string, unknown> = {};

    suiteSetup(() => {
        for (const k of ['showInputBox', 'showInformationMessage', 'showWarningMessage']) {
            saved[k] = win[k];
        }
        win.showInputBox = async () => 'core';
        win.showInformationMessage = async () => undefined;
    });

    suiteTeardown(() => Object.assign(win, saved));

    test('the extension activates on the command in a non-LID workspace', async () => {
        await vscode.commands.executeCommand('lid.initProject');
        assert.ok(vscode.extensions.getExtension(EXTENSION_ID)?.isActive);
    });

    test('scaffolds index.yaml, the arrow doc and the first node\'s intent files', async () => {
        // The command does not await its handler: wait for the last file.
        const files = ['docs/arrows/index.yaml', 'docs/arrows/core/overview.md', 'docs/intent/core/core-specs.md', 'docs/intent/core/core-design.md'];
        await waitFor('scaffold written', async () => (await Promise.all(files.map(exists))).every(Boolean)).catch(() => undefined);
        assert.ok(await exists('docs/arrows/index.yaml'), 'index.yaml not created');
        const index = Buffer.from(await vscode.workspace.fs.readFile(uri('docs/arrows/index.yaml'))).toString();
        assert.match(index, /schema_version: 2/);
        assert.match(index, /\n {2}core:\n/);
        // Same layout `lidc init` and the IntelliJ action produce.
        assert.ok(await exists('docs/intent/core/core-specs.md'), 'core-specs.md not created');
        assert.ok(await exists('docs/intent/core/core-design.md'), 'core-design.md not created');
    });

    test('the scaffolded project passes `lidc check` structurally', function () {
        // .vscode-test.mjs always sets LID_LSP_PATH; lidc sits beside lid-lsp
        // only when lid-cli was built too.
        const lidc = path.join(path.dirname(process.env.LID_LSP_PATH ?? ''), process.platform === 'win32' ? 'lidc.exe' : 'lidc');
        if (!process.env.LID_LSP_PATH || !fs.existsSync(lidc)) {
            this.skip();
        }
        const r = cp.spawnSync(lidc, ['check', '--json', '--only', 'schema,orphan,reference-coherence', '--root', workspaceRoot()], {
            encoding: 'utf8',
        });
        assert.ifError(r.error);
        assert.ok(r.stdout, `lidc check printed nothing (exit ${r.status}): ${r.stderr}`);
        const report = JSON.parse(r.stdout);
        assert.deepStrictEqual(report.findings, [], r.stdout);
    });

    test('running it again on an existing project warns instead of overwriting', async () => {
        let warned = '';
        win.showWarningMessage = async (m: string) => {
            warned = m;
            return undefined;
        };
        await vscode.commands.executeCommand('lid.initProject');
        // The command does not await its handler, so poll for the warning.
        await waitFor('already-exists warning', () => warned);
        assert.match(warned, /already exists/);
    });
});
