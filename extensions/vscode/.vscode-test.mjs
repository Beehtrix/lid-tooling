// End-to-end test configuration for `npx vscode-test` (@vscode/test-cli).
//
// Each run launches a real VS Code with this extension loaded from source
// and opens a fresh copy of a fixture workspace, so tests may edit files
// freely. The extension talks to a real `lid-lsp`: set LID_LSP_PATH to the
// binary to test, else the workspace's debug build is used.

import { cpSync, mkdtempSync, mkdirSync, rmSync, writeFileSync, realpathSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { defineConfig } from '@vscode/test-cli';

const here = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(here, '..', '..');
const exe = process.platform === 'win32' ? 'lid-lsp.exe' : 'lid-lsp';
const serverPath = process.env.LID_LSP_PATH ?? join(repoRoot, 'target', 'debug', exe);
// Inherited by the VS Code process, so tests can find the matching `lidc`.
process.env.LID_LSP_PATH = serverPath;

// Temp folders this run creates, removed when the test CLI exits.
const temps = [];
process.on('exit', () => {
    for (const dir of temps) rmSync(dir, { recursive: true, force: true });
});

function tempDir(prefix) {
    const dir = realpathSync(mkdtempSync(join(tmpdir(), prefix)));
    temps.push(dir);
    return dir;
}

/** Copy `fixture` (or create an empty folder) into a fresh temp workspace. */
function workspace(fixture) {
    const dir = tempDir('lid-e2e-');
    if (fixture) {
        cpSync(join(here, '..', 'test-fixtures', fixture), dir, { recursive: true });
    }
    mkdirSync(join(dir, '.vscode'), { recursive: true });
    writeFileSync(
        join(dir, '.vscode', 'settings.json'),
        JSON.stringify({ 'lid.serverPath': serverPath }, null, 2),
    );
    return dir;
}

const common = {
    version: process.env.VSCODE_VERSION ?? 'stable',
    // Other installed extensions must not interfere; ours is still loaded
    // from extensionDevelopmentPath.
    launchArgs: [
        '--disable-extensions',
        '--disable-workspace-trust',
        // VS Code's IPC socket lives in the user-data dir and macOS caps
        // socket paths at 103 chars, so keep it short and out of the repo.
        `--user-data-dir=${tempDir('lid-ud-')}`,
    ],
    mocha: { ui: 'tdd', timeout: 60_000, color: true },
};

export default defineConfig([
    {
        ...common,
        label: 'project',
        files: 'out-e2e/project/index.e2e.js',
        workspaceFolder: workspace('lid-project'),
    },
    {
        ...common,
        label: 'empty',
        files: 'out-e2e/empty/index.e2e.js',
        workspaceFolder: workspace(undefined),
    },
]);
