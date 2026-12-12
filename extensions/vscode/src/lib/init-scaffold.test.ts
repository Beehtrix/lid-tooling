import * as fs from 'fs';
import * as path from 'path';

import { ScaffoldFs, scaffoldFiles, validateSegmentName, writeScaffold } from './init-scaffold';

function memFs(files: Record<string, string>): ScaffoldFs & { files: Record<string, string> } {
    return {
        files,
        exists: async (rel) => rel in files,
        mkdir: async () => undefined,
        write: async (rel, text) => {
            files[rel] = text;
        },
    };
}

describe('writeScaffold', () => {
    test('an empty workspace gets the four lidc init files', async () => {
        const fs = memFs({});
        const r = await writeScaffold(fs, 'core');
        expect(Object.keys(fs.files).sort()).toEqual([
            'docs/arrows/core/overview.md',
            'docs/arrows/index.yaml',
            'docs/intent/core/core-design.md',
            'docs/intent/core/core-specs.md',
        ]);
        expect(r.kept).toEqual([]);
        expect(fs.files['docs/intent/core/core-specs.md']).toBe('---\nprefix: CORE\n---\n\n# core specs\n');
    });

    test('hand-written intent files and arrow doc survive, as with lidc init', async () => {
        const specs = '---\nprefix: CORE\n---\n\n- [x] **CORE-001**: The system shall keep me.\n';
        const design = '# core design\n\nhand-written\n';
        const arrow = '# core\n\nhand-written arrow doc\n';
        const fs = memFs({
            'docs/intent/core/core-specs.md': specs,
            'docs/intent/core/core-design.md': design,
            'docs/arrows/core/overview.md': arrow,
        });
        const r = await writeScaffold(fs, 'core');
        expect(fs.files['docs/intent/core/core-specs.md']).toBe(specs);
        expect(fs.files['docs/intent/core/core-design.md']).toBe(design);
        expect(fs.files['docs/arrows/core/overview.md']).toBe(arrow);
        expect(r.created).toEqual(['docs/arrows/index.yaml']);
        expect(r.kept.sort()).toEqual([
            'docs/arrows/core/overview.md',
            'docs/intent/core/core-design.md',
            'docs/intent/core/core-specs.md',
        ]);
    });

    test('the scaffold names the same four files', () => {
        expect(scaffoldFiles('a-b').map((f) => f.rel)).toEqual([
            'docs/arrows/index.yaml',
            'docs/arrows/a-b/overview.md',
            'docs/intent/a-b/a-b-specs.md',
            'docs/intent/a-b/a-b-design.md',
        ]);
    });
});

describe('validateSegmentName', () => {
    test.each(['core', 'a', 'a1-b', ' core '])('accepts %p', (v) => {
        expect(validateSegmentName(v)).toBeUndefined();
    });

    test.each(['-a', 'a-', 'A', '1a', ''])('rejects %p', (v) => {
        expect(validateSegmentName(v)).toMatch(/lowercase letter/);
    });
});

describe('scaffoldFiles matches lid-core', () => {
    // The stubs lid-core writes, as its own test pins them
    // (crates/lid-core/src/scaffold.rs, the_stubs_match_the_shared_fixture).
    const fixture = JSON.parse(
        fs.readFileSync(
            path.resolve(__dirname, '../../../../crates/lid-core/tests/fixtures/scaffold-stubs.json'),
            'utf8',
        ),
    ) as { segment: string; prefix: string; specs: string; design: string; arrow: string };
    const seg = fixture.segment;
    const text = (rel: string) => scaffoldFiles(seg).find((f) => f.rel === rel)?.text;

    test('the specs file, with the prefix lidc init derives', () => {
        expect(text(`docs/intent/${seg}/${seg}-specs.md`)).toBe(fixture.specs);
    });

    test('the design doc', () => {
        expect(text(`docs/intent/${seg}/${seg}-design.md`)).toBe(fixture.design);
    });

    test('the arrow doc', () => {
        expect(text(`docs/arrows/${seg}/overview.md`)).toBe(fixture.arrow);
    });
});
