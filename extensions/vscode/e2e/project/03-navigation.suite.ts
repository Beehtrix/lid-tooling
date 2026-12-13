// Hover, Go to Definition, Find References, Completion and workspace
// symbols, driven through VS Code's own provider commands — the same
// path F12 / Shift+F12 / Ctrl+Space / Cmd+T take.

import * as assert from 'assert';
import * as path from 'path';

import * as vscode from 'vscode';

import { activateExtension, hoverText, open, positionOf, waitFor, workspaceRoot } from '../helpers';

const SPECS = 'docs/intent/auth/auth-specs.md';

function rel(u: vscode.Uri): string {
    return path.relative(workspaceRoot(), u.fsPath).split(path.sep).join('/');
}

suite('navigation', () => {
    suiteSetup(activateExtension);

    test('hover on @spec ID shows the spec text and status', async () => {
        const doc = (await open('src/auth.ts')).document;
        const pos = positionOf(doc, 'AUTH-001').translate(0, 2);
        const text = await waitFor('hover', async () => {
            const h = await vscode.commands.executeCommand<vscode.Hover[]>('vscode.executeHoverProvider', doc.uri, pos);
            const t = hoverText(h);
            return t.length > 0 ? t : undefined;
        });
        assert.match(text, /hash passwords/);
        assert.match(text, /implemented|\[x\]/i);
    });

    test('hover on a citation in a shell script shows the spec', async () => {
        const doc = (await open('src/langs/billing.sh')).document;
        const pos = positionOf(doc, 'BILLING-001').translate(0, 2);
        const text = await waitFor('hover in a shell script', async () => {
            const h = await vscode.commands.executeCommand<vscode.Hover[]>('vscode.executeHoverProvider', doc.uri, pos);
            const t = hoverText(h);
            return t.length > 0 ? t : undefined;
        });
        assert.match(text, /charge the card/);
    });

    test('hover on an unknown ID does not show another spec\'s text', async () => {
        const doc = (await open('src/auth.ts')).document;
        const pos = positionOf(doc, 'AUTH-999').translate(0, 2);
        const h = await vscode.commands.executeCommand<vscode.Hover[]>('vscode.executeHoverProvider', doc.uri, pos);
        // Either no hover or one that does not claim a definition.
        assert.doesNotMatch(hoverText(h), /hash passwords/);
    });

    test('go to definition jumps to the spec line', async () => {
        const doc = (await open('src/session.rs')).document;
        const pos = positionOf(doc, 'AUTH-002').translate(0, 2);
        const locs = await waitFor('definition', async () => {
            const l = await vscode.commands.executeCommand<(vscode.Location | vscode.LocationLink)[]>(
                'vscode.executeDefinitionProvider',
                doc.uri,
                pos,
            );
            return l.length > 0 ? l : undefined;
        });
        const first = locs[0];
        const target = 'targetUri' in first ? first.targetUri : first.uri;
        const range = 'targetUri' in first ? first.targetRange : first.range;
        assert.strictEqual(rel(target), SPECS);
        assert.strictEqual(range.start.line, 6);
    });

    test('go to definition works on the second ID of a comma list', async () => {
        const doc = (await open('src/session.rs')).document;
        const pos = positionOf(doc, 'AUTH-002').translate(0, 5);
        const locs = await vscode.commands.executeCommand<(vscode.Location | vscode.LocationLink)[]>(
            'vscode.executeDefinitionProvider',
            doc.uri,
            pos,
        );
        assert.strictEqual(locs.length, 1);
    });

    test('find references on a spec definition lists every citation', async () => {
        const doc = (await open(SPECS)).document;
        const pos = positionOf(doc, 'AUTH-001').translate(0, 2);
        const locs = await waitFor('references', async () => {
            const l = await vscode.commands.executeCommand<vscode.Location[]>(
                'vscode.executeReferenceProvider',
                doc.uri,
                pos,
            );
            return l.length > 0 ? l : undefined;
        });
        const files = [...new Set(locs.map((l) => rel(l.uri)))].sort();
        for (const f of ['src/auth.ts', 'src/session.rs', 'tests/auth.test.ts']) {
            assert.ok(files.includes(f), `references miss ${f}: ${files.join(', ')}`);
        }
    });

    test('find references from a citation in source works too', async () => {
        const doc = (await open('tests/auth.test.ts')).document;
        const pos = positionOf(doc, 'BILLING-001').translate(0, 2);
        const locs = await vscode.commands.executeCommand<vscode.Location[]>(
            'vscode.executeReferenceProvider',
            doc.uri,
            pos,
        );
        const files = [...new Set(locs.map((l) => rel(l.uri)))].sort();
        assert.ok(files.includes('src/session.rs'), files.join(', '));
        assert.ok(files.includes('tests/auth.test.ts'), files.join(', '));
    });

    test('typing `@spec ` offers every known spec ID', async () => {
        const editor = await open('src/auth.ts');
        const end = editor.document.lineAt(editor.document.lineCount - 1).range.end;
        await editor.edit((e) => e.insert(end, '\n// @spec '));
        const pos = editor.document.lineAt(editor.document.lineCount - 1).range.end;
        try {
            const list = await waitFor('completion', async () => {
                const l = await vscode.commands.executeCommand<vscode.CompletionList>(
                    'vscode.executeCompletionItemProvider',
                    editor.document.uri,
                    pos,
                    ' ',
                );
                const labels = l.items.map((i) => (typeof i.label === 'string' ? i.label : i.label.label));
                return labels.some((x) => x.startsWith('AUTH-')) ? labels : undefined;
            });
            for (const id of ['AUTH-001', 'AUTH-002', 'AUTH-003', 'AUTH-004', 'BILLING-001']) {
                assert.ok(list.includes(id), `completion misses ${id}: ${list.join(', ')}`);
            }
        } finally {
            await vscode.commands.executeCommand('undo');
            await vscode.commands.executeCommand('workbench.action.files.revert');
        }
    });

    test('starting a spec line offers the next free spec ID', async () => {
        const editor = await open(SPECS);
        const end = editor.document.lineAt(editor.document.lineCount - 1).range.end;
        await editor.edit((e) => e.insert(end, '\n- [ ] **'));
        const pos = editor.document.lineAt(editor.document.lineCount - 1).range.end;
        try {
            const item = await waitFor('next-ID completion', async () => {
                const l = await vscode.commands.executeCommand<vscode.CompletionList>(
                    'vscode.executeCompletionItemProvider',
                    editor.document.uri,
                    pos,
                    '*',
                );
                return l.items.find((i) => (typeof i.label === 'string' ? i.label : i.label.label) === 'AUTH-005');
            });
            assert.ok(item.insertText instanceof vscode.SnippetString, `snippet expected: ${String(item.insertText)}`);
            assert.strictEqual(item.insertText.value, 'AUTH-005**: The system shall $0');
        } finally {
            await vscode.commands.executeCommand('undo');
            await vscode.commands.executeCommand('workbench.action.files.revert');
        }
    });

    test('workspace symbol search finds spec IDs', async () => {
        await open('src/auth.ts');
        const syms = await waitFor('workspace symbols', async () => {
            const s = await vscode.commands.executeCommand<vscode.SymbolInformation[]>(
                'vscode.executeWorkspaceSymbolProvider',
                'AUTH-00',
            );
            return s.length > 0 ? s : undefined;
        });
        const names = syms.map((s) => s.name);
        assert.ok(names.some((n) => n.includes('AUTH-001')), names.join(', '));
    });
});
