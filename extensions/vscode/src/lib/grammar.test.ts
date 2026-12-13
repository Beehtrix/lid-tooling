// The TextMate injections in package.json. Checked structurally, without a
// tokenizer: which grammars a rule reaches and which scopes it skips.

import * as fs from 'fs';
import * as path from 'path';

interface Grammar {
    scopeName: string;
    path: string;
    injectTo: string[];
}

const root = path.join(__dirname, '..', '..');
const grammars: Grammar[] = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')).contributes
    .grammars;

function load(g: Grammar): { injectionSelector: string; repository: Record<string, { match?: string }> } {
    return JSON.parse(fs.readFileSync(path.join(root, g.path), 'utf8'));
}

/** Grammars with a rule that claims a whole `//` line comment. */
function lineCommentGrammars(): Grammar[] {
    return grammars.filter((g) => Object.values(load(g).repository ?? {}).some((r) => r.match?.startsWith('(//+)')));
}

describe('@spec line-comment injection', () => {
    test('exists', () => {
        expect(lineCommentGrammars()).not.toHaveLength(0);
    });

    test('reaches only Rust and C#, where // starts a line comment', () => {
        // In Python `//` is floor division and in Ruby it can open a regex.
        for (const g of lineCommentGrammars()) {
            expect([...g.injectTo].sort()).toEqual(['source.cs', 'source.rust']);
        }
    });

    test('skips block comments, so a // inside /* … */ cannot swallow its */', () => {
        for (const g of lineCommentGrammars()) {
            const selectors = load(g).injectionSelector.split(',');
            for (const s of selectors) {
                expect(s).toMatch(/-comment\.block\b/);
                expect(s).toMatch(/-string\b/);
            }
        }
    });
});

describe('@spec citation injection', () => {
    test('still reaches every language lid-lsp scans', () => {
        const source = grammars.find((g) => g.scopeName === 'lid.source.injection');
        expect(source?.injectTo).toEqual(expect.arrayContaining(['source.python', 'source.ruby', 'source.rust', 'source.cs']));
        expect(Object.keys(load(source as Grammar).repository)).toContain('at-spec-citation');
    });
});

describe('@spec line-comment rule match', () => {
    // The rule's pattern uses only syntax JavaScript and Oniguruma read the same way.
    const rule = (() => {
        const [g] = lineCommentGrammars();
        const r = Object.values(load(g).repository).find((x) => x.match?.startsWith('(//+)'));
        return new RegExp(r?.match ?? '$^');
    })();

    test('claims a // comment trailing code', () => {
        const m = rule.exec('pub fn logout() {} // @spec AUTH-003');
        expect(m?.index).toBe('pub fn logout() {} '.length);
        expect(m?.[4]).toBe('AUTH-003');
    });

    test('claims /// and //! doc comments, with every cited ID', () => {
        expect(rule.exec('/// @spec AUTH-001, AUTH-002')?.[4]).toBe('AUTH-001, AUTH-002');
        expect(rule.exec('//! see @spec BILLING-001 here')?.[4]).toBe('BILLING-001');
    });

    test('leaves a // comment without a citation to the host grammar', () => {
        expect(rule.exec('// no citation here')).toBeNull();
        expect(rule.exec('// @spec lowercase-id')).toBeNull();
    });
});
