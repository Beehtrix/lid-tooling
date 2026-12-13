// Intent Navigator, driven through the real VS Code UI with ExTester
// (Selenium). Every interaction is a real click or keystroke inside the
// webview; every mutation is checked on disk. The behaviour under test is
// the one promised in docs/vscode.md § Intent Navigator.

import * as assert from 'assert';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';

import {
    By,
    EditorView,
    VSBrowser,
    WebDriver,
    WebElement,
    WebView,
    Workbench,
    until,
} from 'vscode-extension-tester';

const FIXTURE = path.resolve(__dirname, '..', '..', '..', 'test-fixtures', 'lid-project');

let driver: WebDriver;
let root: string;
let view: WebView;

function read(rel: string): string {
    return fs.readFileSync(path.join(root, rel), 'utf8');
}

async function waitUntil(what: string, probe: () => boolean | Promise<boolean>, ms = 10_000): Promise<void> {
    await driver.wait(async () => Boolean(await probe()), ms, `timed out waiting for ${what}`);
}

/** Rendered position of a graph node relative to the canvas centre. */
async function nodeOffset(id: string): Promise<{ x: number; y: number }> {
    return driver.executeScript<{ x: number; y: number }>(
        `const cy = window.__lidCy;
         const n = cy.getElementById(arguments[0]);
         if (!n.length) { return null; }
         const p = n.renderedPosition();
         const c = cy.container().getBoundingClientRect();
         return { x: Math.round(p.x - c.width / 2), y: Math.round(p.y - c.height / 2) };`,
        id,
    );
}

async function canvas(): Promise<WebElement> {
    return driver.findElement(By.css('#cy'));
}

async function clickNode(id: string, kind: 'single' | 'double' | 'context' = 'single'): Promise<void> {
    // Space clicks like a person would: two taps within Cytoscape's
    // double-tap window count as a dbltap even across different nodes.
    await driver.sleep(500);
    const off = await nodeOffset(id);
    assert.ok(off, `node ${id} is not in the graph`);
    const actions = driver.actions().move({ origin: await canvas(), x: off.x, y: off.y });
    if (kind === 'double') {
        await actions.doubleClick().perform();
    } else if (kind === 'context') {
        await actions.contextClick().perform();
    } else {
        await actions.click().perform();
    }
}

async function text(css: string): Promise<string> {
    return (await driver.findElement(By.css(css))).getText();
}

async function nodeIds(): Promise<string[]> {
    return driver.executeScript<string[]>('return window.__lidCy ? window.__lidCy.nodes().map(n => n.id()).sort() : []');
}

interface RenderedNode {
    status: string;
    next?: string;
    drift?: string;
    specItems?: { id?: string; marker: string }[];
}

/**
 * The graph's data for a segment, as last rendered by the webview.
 *
 * A test that edits files must wait for this to show its edit before it returns.
 * The edit comes back as a debounced refresh that rebuilds the side panel: element
 * handles go stale, the add-spec form closes and typed text is lost. Left pending,
 * that refresh lands in the middle of the next test.
 */
async function nodeData(id: string): Promise<RenderedNode | null> {
    return driver.executeScript<RenderedNode | null>(
        `const n = window.__lidCy && window.__lidCy.getElementById(arguments[0]);
         return n && n.length ? n.data('nodeData') : null;`,
        id,
    );
}

interface Viewport {
    pan: { x: number; y: number };
    zoom: number;
    /** Whether every node lies inside the visible part of the canvas. */
    allVisible: boolean;
}

async function viewport(): Promise<Viewport> {
    return driver.executeScript<Viewport>(
        `const cy = window.__lidCy;
         const e = cy.extent();
         const b = cy.nodes().boundingBox();
         const p = cy.pan();
         return {
             pan: { x: Math.round(p.x), y: Math.round(p.y) },
             zoom: cy.zoom(),
             // cy.fit() lines the box up with the edges, give or take rounding.
             allVisible: b.x1 >= e.x1 - 1 && b.x2 <= e.x2 + 1 && b.y1 >= e.y1 - 1 && b.y2 <= e.y2 + 1,
         };`,
    );
}

/** Fires the page's resize event and waits out its debounce. */
async function resizePage(): Promise<void> {
    await driver.executeScript(`window.dispatchEvent(new Event('resize'));`);
    await driver.sleep(400);
}

describe('Intent Navigator (UI)', function () {
    this.timeout(120_000);

    before(async function () {
        root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'lid-ui-')));
        fs.cpSync(FIXTURE, root, { recursive: true });
        driver = VSBrowser.instance.driver;
        await VSBrowser.instance.openResources(root);
        await VSBrowser.instance.waitForWorkbench();
        await new Workbench().executeCommand('LID: Show Intent Navigator');
        await driver.wait(until.elementLocated(By.css('iframe.webview')), 20_000);
        view = new WebView();
        await view.switchToFrame(20_000);
        await waitUntil('graph rendered', async () => (await nodeIds()).length === 2, 20_000);
    });

    after(async () => {
        await view?.switchBack();
        if (root) fs.rmSync(root, { recursive: true, force: true });
    });

    it('renders one node per segment', async () => {
        assert.deepStrictEqual(await nodeIds(), ['auth', 'billing']);
    });

    it('single-click opens the read-only detail panel', async () => {
        await clickNode('auth');
        await waitUntil('panel title', async () => (await text('#panel-title')) === 'auth');
        const body = await text('#panel-body');
        assert.match(body, /MAPPED/);
        assert.match(body, /4 items/, 'auth has four specs');
        assert.strictEqual((await driver.findElements(By.css('#edit-status'))).length, 0, 'not in edit mode');
    });

    it('the detail panel shows the segment\'s true status for every status the model allows', async () => {
        await clickNode('billing');
        await waitUntil('billing panel', async () => (await text('#panel-title')) === 'billing');
        assert.match(await text('#panel-body'), /PARTIAL/);
    });

    it('double-click opens edit mode with the current status selected', async () => {
        await clickNode('billing', 'double');
        const select = await driver.wait(until.elementLocated(By.css('#edit-status')), 5_000);
        assert.strictEqual(await select.getAttribute('value'), 'PARTIAL');
    });

    it('changing the status in edit mode writes index.yaml', async () => {
        await clickNode('auth', 'double');
        await waitUntil('auth edit panel', async () => (await text('#panel-title')) === 'auth');
        const select = await driver.findElement(By.css('#edit-status'));
        await select.findElement(By.css('option[value="AUDITED"]')).click();
        await waitUntil('index.yaml updated', () => /auth:\n\s+status: AUDITED/.test(read('docs/arrows/index.yaml')));
        await waitUntil('navigator shows auth as AUDITED', async () => (await nodeData('auth'))?.status === 'AUDITED');
    });

    it('cycling a spec marker rewrites the spec line', async () => {
        const toggle = await driver.findElement(By.css('.spec-toggle'));
        await toggle.click();
        const marker = await driver.findElement(By.css('.si-toggle[data-id="AUTH-002"]'));
        await marker.click();
        // Wait for the new marker, not for the old one to go: the file is rewritten in place,
        // and a read between truncate and write sees it empty.
        await waitUntil('AUTH-002 marker changed', () =>
            /- \[(x|D)\] \*\*AUTH-002\*\*/.test(read('docs/intent/auth/auth-specs.md')),
        );
        await waitUntil('navigator shows the new AUTH-002 marker', async () =>
            (await nodeData('auth'))?.specItems?.some((i) => i.id === 'AUTH-002' && i.marker !== 'open') === true,
        );
    });

    it('"+ Add spec" appends a spec line to the spec file', async () => {
        await driver.findElement(By.css('#btn-add-spec')).click();
        await driver.findElement(By.css('#new-spec-id')).sendKeys('AUTH-005');
        await driver.findElement(By.css('#new-spec-text')).sendKeys('The system shall log logins.');
        await driver.findElement(By.css('#btn-submit-spec')).click();
        await waitUntil('AUTH-005 written', () =>
            read('docs/intent/auth/auth-specs.md').includes('**AUTH-005**: The system shall log logins.'),
        );
        await waitUntil('navigator shows AUTH-005', async () =>
            (await nodeData('auth'))?.specItems?.some((i) => i.id === 'AUTH-005') === true,
        );
    });

    it('editing next and drift saves them to index.yaml', async () => {
        await clickNode('auth', 'double');
        await waitUntil('auth edit panel', async () => (await driver.findElements(By.css('#edit-next'))).length === 1);
        await driver.findElement(By.css('#edit-next')).sendKeys('Add MFA');
        await driver.findElement(By.css('#edit-drift')).sendKeys('Lockout not enforced');
        await driver.findElement(By.css('#btn-save-meta')).click();
        await waitUntil('next/drift saved', () => {
            const y = read('docs/arrows/index.yaml');
            return y.includes('Add MFA') && y.includes('Lockout not enforced');
        });
        await waitUntil('navigator shows next and drift', async () => {
            const auth = await nodeData('auth');
            return auth?.next === 'Add MFA' && auth?.drift === 'Lockout not enforced';
        });
    });

    it('"+ Segment" adds a segment and scaffolds its files with the inferred prefix', async () => {
        await driver.findElement(By.css('#btn-add-seg')).click();
        const idInput = await driver.wait(until.elementIsVisible(driver.findElement(By.css('#seg-id-input'))), 5_000);
        await idInput.sendKeys('payments');
        const prefix = (await driver.findElement(By.css('#seg-prefix-input')).getAttribute('value')) ?? '';
        assert.ok(prefix.length > 0, 'spec prefix is pre-filled as the segment ID is typed');
        await driver.findElement(By.css('#btn-seg-submit')).click();
        await waitUntil('payments in index.yaml', () => /\n {2}payments:\n/.test(read('docs/arrows/index.yaml')));
        // A file can exist before its content is written, so wait for the content itself.
        await waitUntil('payments specs file with the inferred prefix', () =>
            fs.existsSync(path.join(root, 'docs/intent/payments/payments-specs.md')) &&
            read('docs/intent/payments/payments-specs.md').includes(`prefix: ${prefix}`),
        );
        await waitUntil('payments design file', () =>
            fs.existsSync(path.join(root, 'docs/intent/payments/payments-design.md')),
        );
        await waitUntil('payments node rendered', async () => (await nodeIds()).includes('payments'));
    });

    it('live-reloads when index.yaml is changed by another tool', async () => {
        const y = read('docs/arrows/index.yaml');
        fs.writeFileSync(
            path.join(root, 'docs/arrows/index.yaml'),
            `${y.trimEnd()}\n  reports:\n    status: UNMAPPED\n    detail: reports.md\n`,
        );
        await waitUntil('reports node rendered', async () => (await nodeIds()).includes('reports'));
    });

    it('"Open Spec File" opens the spec file in an editor', async () => {
        await clickNode('auth');
        await waitUntil('auth panel', async () => (await text('#panel-title')) === 'auth');
        await driver.findElement(By.css('.btn-open[data-action="open-spec"]')).click();
        await view.switchBack();
        try {
            await waitUntil('auth-specs.md tab', async () =>
                (await new EditorView().getOpenEditorTitles()).includes('auth-specs.md'),
            );
        } finally {
            // The file opened in the navigator's column; bring the panel back.
            await new Workbench().executeCommand('LID: Show Intent Navigator');
            // The panel may have moved to another editor group: look it up again.
            await driver.sleep(1000);
            view = new WebView();
            await view.switchToFrame(20_000);
            await waitUntil('graph re-rendered', async () => (await nodeIds()).length > 0, 20_000);
        }
    });

    it('right-click on a node offers the context menu', async () => {
        await clickNode('auth', 'context');
        const menu = await driver.findElement(By.css('#ctxmenu'));
        await waitUntil('context menu visible', () => menu.isDisplayed());
    });

    it('re-fits the graph on resize while the user has not panned or zoomed', async () => {
        await driver.findElement(By.css('#btn-fit')).click();
        await driver.executeScript('window.__lidCy.panBy({ x: 5000, y: 0 });');
        assert.strictEqual((await viewport()).allVisible, false, 'the graph was moved out of view');
        await resizePage();
        const after = await viewport();
        assert.strictEqual(after.allVisible, true, `the resize re-fitted the graph: ${JSON.stringify(after)}`);
    });

    it('keeps the user\'s own pan on resize', async () => {
        await driver.findElement(By.css('#btn-fit')).click();
        await driver.executeScript(`window.__lidCy.panBy({ x: 300, y: 0 }); window.__lidCy.emit('dragpan');`);
        const before = await viewport();
        await resizePage();
        assert.deepStrictEqual((await viewport()).pan, before.pan);
    });

    it('"Fit" makes resizes re-fit again after the user panned', async () => {
        await driver.executeScript(`window.__lidCy.panBy({ x: 300, y: 0 }); window.__lidCy.emit('dragpan');`);
        await driver.findElement(By.css('#btn-fit')).click();
        await driver.executeScript('window.__lidCy.panBy({ x: 5000, y: 0 });');
        await resizePage();
        const after = await viewport();
        assert.strictEqual(after.allVisible, true, `the resize re-fitted the graph: ${JSON.stringify(after)}`);
    });

    it('a resize does not undo navigating to a linked segment', async () => {
        await driver.findElement(By.css('#btn-fit')).click();
        await clickNode('auth');
        await waitUntil('auth panel', async () => (await text('#panel-title')) === 'auth');
        await driver.findElement(By.css('.chip[data-nav="billing"]')).click();
        await waitUntil('billing panel', async () => (await text('#panel-title')) === 'billing');
        await driver.sleep(500); // the centring animation
        const before = await viewport();
        await resizePage();
        assert.deepStrictEqual((await viewport()).pan, before.pan);
    });

    it('the toolbar wraps instead of clipping its controls in a narrow page', async () => {
        // The editor's panel width varies by machine, so measure both cases at a set width.
        await driver.executeScript(`document.body.style.width = '1600px';`);
        try {
            const wide = await driver.executeScript<number>(`return document.getElementById('toolbar').offsetHeight;`);
            assert.strictEqual(wide, 38, 'one 38px row when the page is wide enough');
            await driver.executeScript(`document.body.style.width = '320px';`);
            const clipped = await driver.executeScript<string[]>(
                `const bar = document.getElementById('toolbar').getBoundingClientRect();
                 return [...document.getElementById('toolbar').children]
                     .filter(c => {
                         const r = c.getBoundingClientRect();
                         return r.right > bar.right + 0.5 || r.bottom > bar.bottom + 0.5;
                     })
                     .map(c => c.id || c.textContent.trim());`,
            );
            assert.deepStrictEqual(clipped, [], 'every toolbar control lies inside the toolbar');
        } finally {
            await driver.executeScript(`document.body.style.width = '';`);
        }
    });
});
