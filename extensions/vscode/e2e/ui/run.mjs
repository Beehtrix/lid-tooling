// Launch the ExTester UI suite: packages the extension as a .vsix,
// installs it into a downloaded VS Code, and runs out-e2e/ui/*.ui.js.
//
// ExTester keeps VS Code's user data under its storage folder, and VS
// Code's IPC socket lives there; macOS caps socket paths at 103 chars, so
// the storage must not sit under the (deep) repo checkout. It is per
// checkout (EXTEST_STORAGE overrides it), so UI runs from two checkouts do
// not share VS Code's user data or overwrite each other's lid.serverPath.

import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const extRoot = resolve(here, '..', '..');
const repoRoot = resolve(extRoot, '..', '..');
const exe = process.platform === 'win32' ? 'lid-lsp.exe' : 'lid-lsp';
const serverPath = process.env.LID_LSP_PATH ?? join(repoRoot, 'target', 'debug', exe);

const checkout = createHash('sha256').update(extRoot).digest('hex').slice(0, 8);
const storage = process.env.EXTEST_STORAGE ?? join(tmpdir(), `lid-extest-${checkout}`);
mkdirSync(storage, { recursive: true });
const settings = join(storage, 'lid-settings.json');
writeFileSync(
    settings,
    JSON.stringify(
        {
            'lid.serverPath': serverPath,
            'security.workspace.trust.enabled': false,
            'workbench.startupEditor': 'none',
            'extensions.autoUpdate': false,
        },
        null,
        2,
    ),
);

const args = [
    'extest',
    'setup-and-run',
    'out-e2e/ui/*.ui.js',
    '--storage',
    storage,
    '--code_settings',
    settings,
    '--mocha_config',
    join(here, 'mocharc.json'),
];
if (process.env.VSCODE_VERSION) {
    args.push('--code_version', process.env.VSCODE_VERSION);
}

// Package the Navigator page with the hook the suite reads the graph from
// (extensions/navigator-ui/build.mjs); release packages leave it out.
process.env.LID_NAVIGATOR_TEST_HOOKS = '1';
const r = spawnSync('npx', args, { cwd: extRoot, stdio: 'inherit', shell: process.platform === 'win32' });
process.exit(r.status ?? 1);
