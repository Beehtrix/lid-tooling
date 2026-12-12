// Bundle src/main.ts into dist/navigator.js.
//
// LID_NAVIGATOR_TEST_HOOKS=1 builds the variant the real-IDE UI suites drive:
// it exposes the Cytoscape core as `window.cy` and `window.__lidCy`, since
// graph nodes exist only on the canvas. Every other build leaves the hook out,
// and checks that it did.

import { build } from 'esbuild';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const outfile = join(here, 'dist', 'navigator.js');
const testHooks = process.env.LID_NAVIGATOR_TEST_HOOKS === '1';

await build({
    entryPoints: [join(here, 'src', 'main.ts')],
    bundle: true,
    outfile,
    platform: 'browser',
    format: 'iife',
    loader: { '.css': 'text' },
    minify: true,
    legalComments: 'none',
    define: { LID_TEST_HOOKS: String(testHooks) },
});

if (readFileSync(outfile, 'utf8').includes('__lidCy') !== testHooks) {
    console.error(
        testHooks
            ? 'dist/navigator.js lacks the UI-test hook (window.__lidCy) although LID_NAVIGATOR_TEST_HOOKS=1'
            : 'dist/navigator.js exposes the UI-test hook (window.__lidCy): keep it behind LID_TEST_HOOKS',
    );
    process.exit(1);
}
